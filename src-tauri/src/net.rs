use futures_util::StreamExt;
use reqwest::Client;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::audio::AudioInput;

const MEMORY_FIRST_LIMIT_BYTES: u64 = 24 * 1024 * 1024; // 24 MiB: stays in RAM (zero %TEMP% I/O / Defender delay)
const PARALLEL_THRESHOLD_BYTES: u64 = 512 * 1024; // 512 KiB
const PARALLEL_CHUNK_BYTES: u64 = 1024 * 1024; // 1 MiB chunks
const PARALLEL_WORKERS: usize = 3;

/// Memory-First Smart Downloader:
/// - Tracks < 24 MiB download directly into RAM (`AudioInput::InMemory`), bypassing disk temp & Windows Defender scan lag.
/// - Long mixes / podcasts >= 24 MiB spill seamlessly to a streaming temp file (`AudioInput::TempFile`).
pub async fn download_smart_input<F>(
    client: &Client,
    url: &str,
    user_agent: &str,
    ext: &str,
    expected_len: Option<u64>,
    cancel: &CancellationToken,
    on_bytes: F,
) -> Result<AudioInput, String>
where
    F: Fn(u64, Option<u64>, u64) + Send + Sync + Clone + 'static,
{
    if cancel.is_cancelled() {
        return Err("Cancelled by user".to_string());
    }

    // Known size fits in memory -> fast parallel Range chunks directly into Vec<u8> (zero disk I/O!)
    if let Some(total) = expected_len {
        if total > 0 && total < MEMORY_FIRST_LIMIT_BYTES && total >= PARALLEL_THRESHOLD_BYTES {
            match download_parallel_in_memory(client, url, user_agent, total, cancel, on_bytes.clone()).await {
                Ok(bytes) => {
                    return Ok(AudioInput::InMemory {
                        bytes,
                        ext: ext.to_string(),
                    });
                }
                Err(e) if cancel.is_cancelled() => return Err(e),
                Err(_) => {
                    // Fall through to sequential memory-first stream
                }
            }
        }
    }

    // Large known file (>= 24 MiB) -> spill straight to temp file with parallel Range chunking
    if let Some(total) = expected_len {
        if total >= MEMORY_FIRST_LIMIT_BYTES {
            let temp_path = crate::storage::temp_dir_path().join(format!(
                "bad_spill_{}.{}",
                uuid::Uuid::new_v4(),
                ext
            ));
            let res = download_to_file_resumable(
                client,
                url,
                user_agent,
                &temp_path,
                Some(total),
                cancel,
                on_bytes,
            )
            .await;
            return match res {
                Ok(_) => Ok(AudioInput::TempFile {
                    path: temp_path,
                    ext: ext.to_string(),
                }),
                Err(e) => {
                    let _ = tokio::fs::remove_file(&temp_path).await;
                    Err(e)
                }
            };
        }
    }

    // Sequential Memory-First with automatic spill-to-disk if stream exceeds 24 MiB
    download_sequential_smart(client, url, user_agent, ext, expected_len, cancel, on_bytes).await
}

async fn download_parallel_in_memory<F>(
    client: &Client,
    url: &str,
    user_agent: &str,
    total_len: u64,
    cancel: &CancellationToken,
    on_bytes: F,
) -> Result<Vec<u8>, String>
where
    F: Fn(u64, Option<u64>, u64) + Send + Sync + 'static,
{
    let mut ranges: Vec<(usize, u64, u64)> = Vec::new();
    let mut start = 0u64;
    let mut idx = 0usize;
    while start < total_len {
        let end = (start + PARALLEL_CHUNK_BYTES - 1).min(total_len - 1);
        ranges.push((idx, start, end));
        start = end + 1;
        idx += 1;
    }

    let chunk_count = ranges.len();
    let downloaded = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let cb = Arc::new(on_bytes);

    let mut slots: Vec<Option<Vec<u8>>> = vec![None; chunk_count];

    let mut stream = futures_util::stream::iter(ranges)
        .map(|(slot_idx, range_start, range_end)| {
            let client = client.clone();
            let url = url.to_string();
            let ua = user_agent.to_string();
            let cancel = cancel.clone();
            let counter = downloaded.clone();
            let cb_inner = cb.clone();

            async move {
                let mut last_err = String::new();
                for attempt in 0..3u32 {
                    if cancel.is_cancelled() {
                        return Err("Cancelled by user".to_string());
                    }
                    if attempt > 0 {
                        tokio::time::sleep(Duration::from_millis(300 * (1 << attempt))).await;
                    }

                    let req = client
                        .get(&url)
                        .header(reqwest::header::USER_AGENT, &ua)
                        .header(
                            reqwest::header::RANGE,
                            format!("bytes={}-{}", range_start, range_end),
                        );

                    let resp = match tokio::select! {
                        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
                        r = req.send() => r,
                    } {
                        Ok(r) => r,
                        Err(e) => {
                            last_err = format!("Chunk network error: {}", e);
                            continue;
                        }
                    };

                    if resp.status().as_u16() != 206 && resp.status().as_u16() != 200 {
                        last_err = format!("Chunk HTTP {}", resp.status());
                        if resp.status().is_client_error() && resp.status().as_u16() != 429 {
                            return Err(last_err);
                        }
                        continue;
                    }
                    if resp.status().as_u16() == 200 && range_start > 0 {
                        return Err("Server ignored Range header".to_string());
                    }

                    let mut chunk_buf = Vec::with_capacity((range_end - range_start + 1) as usize);
                    let mut body = resp.bytes_stream();
                    let mut failed = false;

                    while let Some(item) = tokio::select! {
                        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
                        next = body.next() => next,
                    } {
                        match item {
                            Ok(bytes) => {
                                chunk_buf.extend_from_slice(&bytes);
                                let len = bytes.len() as u64;
                                let total_now = counter.fetch_add(len, Ordering::Relaxed) + len;
                                let elapsed = started.elapsed().as_secs_f64().max(0.05);
                                let speed = (total_now as f64 / elapsed) as u64;
                                cb_inner(total_now.min(total_len), Some(total_len), speed);
                            }
                            Err(e) => {
                                counter.fetch_sub(chunk_buf.len() as u64, Ordering::Relaxed);
                                last_err = format!("Chunk stream error: {}", e);
                                failed = true;
                                break;
                            }
                        }
                    }

                    if !failed && !chunk_buf.is_empty() {
                        return Ok((slot_idx, chunk_buf));
                    }
                }
                Err(last_err)
            }
        })
        .buffer_unordered(PARALLEL_WORKERS);

    while let Some(res) = stream.next().await {
        let (slot_idx, data) = res?;
        slots[slot_idx] = Some(data);
    }

    let mut assembled = Vec::with_capacity(total_len as usize);
    for piece in slots.into_iter().flatten() {
        assembled.extend_from_slice(&piece);
    }
    if assembled.is_empty() {
        return Err("Empty stream response".to_string());
    }
    Ok(assembled)
}

async fn download_sequential_smart<F>(
    client: &Client,
    url: &str,
    user_agent: &str,
    ext: &str,
    expected_len: Option<u64>,
    cancel: &CancellationToken,
    on_bytes: F,
) -> Result<AudioInput, String>
where
    F: Fn(u64, Option<u64>, u64) + Send + Sync,
{
    let mut mem_buf: Vec<u8> = Vec::with_capacity(
        expected_len
            .map(|n| n.min(8 * 1024 * 1024) as usize)
            .unwrap_or(256 * 1024),
    );
    let mut spill_path: Option<std::path::PathBuf> = None;
    let mut offset = 0u64;
    let mut total_len = expected_len;
    let started = Instant::now();
    let mut last_emit = Instant::now() - Duration::from_millis(200);
    let mut last_err = String::new();

    for attempt in 0..3u32 {
        if cancel.is_cancelled() {
            if let Some(p) = spill_path {
                let _ = tokio::fs::remove_file(p).await;
            }
            return Err("Cancelled by user".to_string());
        }
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(350 * (1 << attempt))).await;
        }

        let mut req = client
            .get(url)
            .header(reqwest::header::USER_AGENT, user_agent);
        if offset > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={}-", offset));
        }

        let resp = match tokio::select! {
            _ = cancel.cancelled() => {
                if let Some(p) = spill_path { let _ = tokio::fs::remove_file(p).await; }
                return Err("Cancelled by user".to_string());
            },
            r = req.send() => r,
        } {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("Network request failed: {}", e);
                continue;
            }
        };

        let status = resp.status();
        if !status.is_success() {
            last_err = format!("Stream returned HTTP {}", status);
            if status.is_client_error() && status.as_u16() != 429 {
                if let Some(p) = spill_path {
                    let _ = tokio::fs::remove_file(p).await;
                }
                return Err(last_err);
            }
            continue;
        }

        if status.as_u16() == 200 {
            offset = 0;
            mem_buf.clear();
            if let Some(ref p) = spill_path {
                let _ = tokio::fs::remove_file(p).await;
                spill_path = None;
            }
            if let Some(cl) = resp.content_length() {
                total_len = Some(cl);
            }
        } else if total_len.is_none() {
            if let Some(cl) = resp.content_length() {
                total_len = Some(offset + cl);
            }
        }

        let mut spill_file: Option<tokio::fs::File> = if let Some(ref p) = spill_path {
            Some(
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(p)
                    .await
                    .map_err(|e| format!("Failed opening spill file: {}", e))?,
            )
        } else {
            None
        };

        let mut stream = resp.bytes_stream();
        let mut broken = false;

        while let Some(item) = tokio::select! {
            _ = cancel.cancelled() => {
                drop(spill_file);
                if let Some(p) = spill_path { let _ = tokio::fs::remove_file(p).await; }
                return Err("Cancelled by user".to_string());
            },
            next = stream.next() => next,
        } {
            match item {
                Ok(bytes) => {
                    let len = bytes.len() as u64;
                    if spill_file.is_none() && (mem_buf.len() as u64 + len) >= MEMORY_FIRST_LIMIT_BYTES {
                        let p = crate::storage::temp_dir_path().join(format!(
                            "bad_spill_{}.{}",
                            uuid::Uuid::new_v4(),
                            ext
                        ));
                        let mut f = tokio::fs::File::create(&p)
                            .await
                            .map_err(|e| format!("Failed creating spill file: {}", e))?;
                        f.write_all(&mem_buf)
                            .await
                            .map_err(|e| format!("Failed spilling buffer: {}", e))?;
                        mem_buf.clear();
                        mem_buf.shrink_to_fit();
                        spill_path = Some(p);
                        spill_file = Some(f);
                    }

                    if let Some(f) = spill_file.as_mut() {
                        f.write_all(&bytes)
                            .await
                            .map_err(|e| format!("Failed writing spill file: {}", e))?;
                    } else {
                        mem_buf.extend_from_slice(&bytes);
                    }

                    offset += len;
                    if last_emit.elapsed() >= Duration::from_millis(80) {
                        let elapsed = started.elapsed().as_secs_f64().max(0.05);
                        let speed = (offset as f64 / elapsed) as u64;
                        on_bytes(offset, total_len, speed);
                        last_emit = Instant::now();
                    }
                }
                Err(e) => {
                    last_err = format!("Stream interrupted at {} bytes: {}", offset, e);
                    broken = true;
                    break;
                }
            }
        }

        if let Some(mut f) = spill_file {
            f.flush().await.ok();
        }

        if !broken && offset > 0 {
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            let speed = (offset as f64 / elapsed) as u64;
            on_bytes(offset, total_len.or(Some(offset)), speed);

            if let Some(p) = spill_path {
                return Ok(AudioInput::TempFile {
                    path: p,
                    ext: ext.to_string(),
                });
            }
            return Ok(AudioInput::InMemory {
                bytes: mem_buf,
                ext: ext.to_string(),
            });
        }
    }

    if let Some(p) = spill_path {
        let _ = tokio::fs::remove_file(p).await;
    }
    Err(if last_err.is_empty() {
        "Download failed after 3 attempts".to_string()
    } else {
        last_err
    })
}

async fn download_to_file_resumable<F>(
    client: &Client,
    url: &str,
    user_agent: &str,
    dest: &Path,
    expected_len: Option<u64>,
    cancel: &CancellationToken,
    on_bytes: F,
) -> Result<u64, String>
where
    F: Fn(u64, Option<u64>, u64) + Send + Sync + Clone + 'static,
{
    let total_len = expected_len.ok_or_else(|| "Missing length".to_string())?;
    let f = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Failed creating temp file: {}", e))?;
    f.set_len(total_len)
        .await
        .map_err(|e| format!("Failed pre-allocating temp file: {}", e))?;
    drop(f);

    let mut ranges: Vec<(u64, u64)> = Vec::new();
    let mut start = 0u64;
    while start < total_len {
        let end = (start + PARALLEL_CHUNK_BYTES - 1).min(total_len - 1);
        ranges.push((start, end));
        start = end + 1;
    }

    let downloaded = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let dest_owned = dest.to_path_buf();
    let url_owned = url.to_string();
    let ua_owned = user_agent.to_string();
    let client_owned = client.clone();
    let cancel_owned = cancel.clone();
    let on_bytes_arc = Arc::new(on_bytes);

    let mut tasks = futures_util::stream::iter(ranges)
        .map(|(range_start, range_end)| {
            let client = client_owned.clone();
            let url = url_owned.clone();
            let ua = ua_owned.clone();
            let dest_path = dest_owned.clone();
            let cancel = cancel_owned.clone();
            let counter = downloaded.clone();
            let cb = on_bytes_arc.clone();

            async move {
                let mut last_err = String::new();
                for attempt in 0..3u32 {
                    if cancel.is_cancelled() {
                        return Err("Cancelled by user".to_string());
                    }
                    if attempt > 0 {
                        tokio::time::sleep(Duration::from_millis(350 * (1 << attempt))).await;
                    }
                    let req = client
                        .get(&url)
                        .header(reqwest::header::USER_AGENT, &ua)
                        .header(
                            reqwest::header::RANGE,
                            format!("bytes={}-{}", range_start, range_end),
                        );
                    let resp = match tokio::select! {
                        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
                        r = req.send() => r,
                    } {
                        Ok(r) => r,
                        Err(e) => {
                            last_err = format!("Chunk network error: {}", e);
                            continue;
                        }
                    };

                    if resp.status().as_u16() != 206 && resp.status().as_u16() != 200 {
                        last_err = format!("Chunk HTTP {}", resp.status());
                        if resp.status().is_client_error() && resp.status().as_u16() != 429 {
                            return Err(last_err);
                        }
                        continue;
                    }

                    let mut file = tokio::fs::OpenOptions::new()
                        .write(true)
                        .open(&dest_path)
                        .await
                        .map_err(|e| format!("Failed opening spill file: {}", e))?;
                    file.seek(std::io::SeekFrom::Start(range_start))
                        .await
                        .map_err(|e| format!("Seek failed: {}", e))?;

                    let mut stream = resp.bytes_stream();
                    let mut written_this = 0u64;
                    let mut failed = false;

                    while let Some(item) = tokio::select! {
                        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
                        next = stream.next() => next,
                    } {
                        match item {
                            Ok(bytes) => {
                                file.write_all(&bytes)
                                    .await
                                    .map_err(|e| format!("Temp write error: {}", e))?;
                                let len = bytes.len() as u64;
                                written_this += len;
                                let total_now = counter.fetch_add(len, Ordering::Relaxed) + len;
                                let elapsed = started.elapsed().as_secs_f64().max(0.05);
                                let speed = (total_now as f64 / elapsed) as u64;
                                cb(total_now.min(total_len), Some(total_len), speed);
                            }
                            Err(e) => {
                                counter.fetch_sub(written_this, Ordering::Relaxed);
                                last_err = format!("Chunk stream error: {}", e);
                                failed = true;
                                break;
                            }
                        }
                    }

                    if !failed {
                        file.flush().await.ok();
                        return Ok(());
                    }
                }
                Err(last_err)
            }
        })
        .buffer_unordered(PARALLEL_WORKERS);

    while let Some(res) = tasks.next().await {
        res?;
    }

    Ok(total_len)
}
