use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};
use futures_util::StreamExt;
use serde::Serialize;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use bad_core::audio::{transcode_input_streaming, AudioInput, TranscodeOptions};
use bad_core::detector::{clean_url, detect_platform, fetch_link_preview, parse_batch_input};
use bad_core::models::{
    AppSettings, AudioFormat, DuplicateMode, FilenameTemplate, GlassMode, Platform, SampleRateMode,
    ThemeMode, TrackEntry,
};
use bad_core::storage::{
    default_output_dir, downloaded_dir_for, resolve_output_file, sweep_stale_temp_and_part_files,
    write_error_log,
};
use bad_core::{build_http_client, download_for_platform, read_local_metadata};

#[derive(Parser, Debug)]
#[command(
    name = "bad",
    version,
    about = "BaD (Batch Audio Downloader) — Universal native Rust CLI for YouTube, SoundCloud, and Bandcamp",
    long_about = "BaD (Batch Audio Downloader)\n\nStandalone native Rust audio downloader & processor for YouTube, SoundCloud, and Bandcamp.\nZero yt-dlp, zero ffmpeg, zero Python/Node runtime required.\n\nExamples:\n  bad \"https://youtu.be/jNQXAC9IVRw\" -f wav\n  bad -a links.txt -f mp3_320 -j 4 --normalize --trim-silence\n  cat links.txt | bad -a - -f ogg --jsonl\n  bad info \"https://youtu.be/jNQXAC9IVRw\" --json\n  bad convert track.wav -f mp3_320 --normalize\n  bad clip track.wav --start 0:15 --end 0:45 -f wav",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// One or more URLs (YouTube, SoundCloud, Bandcamp)
    #[arg(value_name = "URL")]
    urls: Vec<String>,

    /// Output audio format: wav, mp3_128 (128k), mp3_320 (320k/mp3), ogg
    #[arg(short = 'f', long = "format", default_value = "mp3_320", value_parser = parse_format)]
    format: AudioFormat,

    /// Base output directory (default: Documents/BaD)
    #[arg(short = 'o', long = "output", value_name = "DIR")]
    output: Option<PathBuf>,

    /// Save directly into --output directory without downloaded/<platform>/ subfolders
    #[arg(long = "flat")]
    flat: bool,

    /// Read URLs from a text/csv/m3u file, or '-' to read from stdin
    #[arg(short = 'a', long = "batch-file", value_name = "FILE")]
    batch_file: Option<String>,

    /// Maximum concurrent downloads (1-8)
    #[arg(short = 'j', long = "jobs", default_value_t = 2)]
    jobs: usize,

    /// ITU-R BS.1770-4 / EBU R128 loudness normalization (-14.0 LUFS, -1.0 dBTP)
    #[arg(long = "normalize")]
    normalize: bool,

    /// Trim leading and trailing silence (-54 dBFS with 10ms fade)
    #[arg(long = "trim-silence")]
    trim_silence: bool,

    /// Target sample rate via rubato FFT resampler
    #[arg(long = "sample-rate", value_enum, default_value_t = CliSampleRate::Original)]
    sample_rate: CliSampleRate,

    /// Optional clip range after download, e.g. '0:15-0:45' or '10-35.5'
    #[arg(long = "clip", value_name = "START-END", value_parser = parse_clip_range)]
    clip: Option<(f32, f32)>,

    /// Filename template
    #[arg(long = "naming", value_enum, default_value_t = CliNaming::ArtistTitle)]
    naming: CliNaming,

    /// Behavior when output file already exists
    #[arg(long = "if-exists", value_enum, default_value_t = CliDuplicate::Rename)]
    if_exists: CliDuplicate,

    /// Prefer YouTube WebM Opus stream before M4A AAC
    #[arg(long = "prefer-opus")]
    prefer_opus: bool,

    /// Stream real-time NDJSON progress/result events to stdout (for bots, GUIs, pipelines)
    #[arg(long = "jsonl")]
    jsonl: bool,

    /// Print final summary as a single JSON array to stdout
    #[arg(long = "json")]
    json: bool,

    /// Print only saved output file paths (one per line) to stdout
    #[arg(long = "print-path")]
    print_path: bool,

    /// Suppress human-readable stderr progress output
    #[arg(short = 'q', long = "quiet")]
    quiet: bool,

    /// Do not write error log files into not_downloaded/<platform>/
    #[arg(long = "no-error-logs")]
    no_error_logs: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Fetch link metadata without downloading (yt-dlp -J style)
    Info {
        /// One or more URLs
        #[arg(required = true)]
        urls: Vec<String>,
        /// Output JSON to stdout
        #[arg(long = "json")]
        json: bool,
    },

    /// Parse, sanitize tracking params, and classify URLs (reads stdin if '-' or omitted)
    Detect {
        /// URLs or raw text; pass '-' to read stdin
        inputs: Vec<String>,
        /// Output JSON to stdout
        #[arg(long = "json")]
        json: bool,
    },

    /// Convert a local audio file between WAV, MP3 128k, MP3 320k, and OGG (original untouched)
    Convert {
        /// Input audio file path
        input: PathBuf,
        /// Target format: wav, mp3_128, mp3_320, ogg
        #[arg(short = 'f', long = "format", default_value = "mp3_320", value_parser = parse_format)]
        format: AudioFormat,
        /// Output file path or target directory (default: alongside input file)
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// Normalize loudness (-14.0 LUFS, -1.0 dBTP)
        #[arg(long = "normalize")]
        normalize: bool,
        /// Trim leading and trailing silence
        #[arg(long = "trim-silence")]
        trim_silence: bool,
        /// Resample output via rubato FFT
        #[arg(long = "sample-rate", value_enum, default_value_t = CliSampleRate::Original)]
        sample_rate: CliSampleRate,
        /// Print result as JSON to stdout
        #[arg(long = "json")]
        json: bool,
        /// Print only the output file path to stdout
        #[arg(long = "print-path")]
        print_path: bool,
    },

    /// Extract a trimmed segment from a local audio file with 10ms anti-click fade (original untouched)
    Clip {
        /// Input audio file path
        input: PathBuf,
        /// Clip start timestamp (seconds, MM:SS, or HH:MM:SS)
        #[arg(long = "start", value_parser = parse_timestamp)]
        start: f32,
        /// Clip end timestamp (seconds, MM:SS, or HH:MM:SS)
        #[arg(long = "end", value_parser = parse_timestamp)]
        end: f32,
        /// Target format: wav, mp3_128, mp3_320, ogg
        #[arg(short = 'f', long = "format", default_value = "mp3_320", value_parser = parse_format)]
        format: AudioFormat,
        /// Output file path or target directory
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// Normalize loudness (-14.0 LUFS, -1.0 dBTP)
        #[arg(long = "normalize")]
        normalize: bool,
        /// Resample output via rubato FFT
        #[arg(long = "sample-rate", value_enum, default_value_t = CliSampleRate::Original)]
        sample_rate: CliSampleRate,
        /// Print result as JSON to stdout
        #[arg(long = "json")]
        json: bool,
        /// Print only the output file path to stdout
        #[arg(long = "print-path")]
        print_path: bool,
    },

    /// Generate shell autocompletion script (bash, zsh, fish, powershell)
    Completions {
        /// Target shell
        shell: Shell,
    },
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliSampleRate {
    Original,
    #[value(name = "44100", alias = "44.1k", alias = "hz_44100")]
    Hz44100,
    #[value(name = "48000", alias = "48k", alias = "hz_48000")]
    Hz48000,
}

impl From<CliSampleRate> for SampleRateMode {
    fn from(v: CliSampleRate) -> Self {
        match v {
            CliSampleRate::Original => SampleRateMode::Original,
            CliSampleRate::Hz44100 => SampleRateMode::Hz44100,
            CliSampleRate::Hz48000 => SampleRateMode::Hz48000,
        }
    }
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliNaming {
    #[value(name = "artist-title", alias = "artist_title")]
    ArtistTitle,
    #[value(name = "title", alias = "title_only")]
    Title,
}

impl From<CliNaming> for FilenameTemplate {
    fn from(v: CliNaming) -> Self {
        match v {
            CliNaming::ArtistTitle => FilenameTemplate::ArtistTitle,
            CliNaming::Title => FilenameTemplate::TitleOnly,
        }
    }
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliDuplicate {
    Rename,
    Skip,
}

impl From<CliDuplicate> for DuplicateMode {
    fn from(v: CliDuplicate) -> Self {
        match v {
            CliDuplicate::Rename => DuplicateMode::Rename,
            CliDuplicate::Skip => DuplicateMode::Skip,
        }
    }
}

#[derive(Serialize)]
struct DownloadRecord {
    ok: bool,
    url: String,
    platform: Platform,
    format: AudioFormat,
    title: Option<String>,
    output_path: Option<String>,
    duration_secs: Option<f32>,
    file_size_bytes: Option<u64>,
    lufs: Option<f32>,
    true_peak_db: Option<f32>,
    source_info: Option<String>,
    skipped: bool,
    tracks: Option<Vec<TrackEntry>>,
    error: Option<String>,
    error_log_path: Option<String>,
}

#[derive(Serialize)]
struct LocalTransformRecord {
    ok: bool,
    input_path: String,
    output_path: String,
    format: AudioFormat,
    duration_secs: f32,
    sample_rate: u32,
    file_size_bytes: u64,
    lufs: f32,
    true_peak_db: f32,
}

fn parse_format(raw: &str) -> Result<AudioFormat, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "wav" => Ok(AudioFormat::Wav),
        "mp3_128" | "mp3128" | "128" | "128k" => Ok(AudioFormat::Mp3128),
        "mp3_320" | "mp3320" | "320" | "320k" | "mp3" => Ok(AudioFormat::Mp3320),
        "ogg" | "vorbis" => Ok(AudioFormat::Ogg),
        other => Err(format!(
            "Unsupported format '{}' (expected: wav, mp3_128, mp3_320, ogg)",
            other
        )),
    }
}

fn parse_timestamp(raw: &str) -> Result<f32, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Empty timestamp".to_string());
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        1 => parts[0]
            .parse::<f32>()
            .map_err(|_| format!("Invalid seconds '{}'", s)),
        2 => {
            let mins = parts[0]
                .parse::<f32>()
                .map_err(|_| format!("Invalid minutes in '{}'", s))?;
            let secs = parts[1]
                .parse::<f32>()
                .map_err(|_| format!("Invalid seconds in '{}'", s))?;
            Ok(mins * 60.0 + secs)
        }
        3 => {
            let hrs = parts[0]
                .parse::<f32>()
                .map_err(|_| format!("Invalid hours in '{}'", s))?;
            let mins = parts[1]
                .parse::<f32>()
                .map_err(|_| format!("Invalid minutes in '{}'", s))?;
            let secs = parts[2]
                .parse::<f32>()
                .map_err(|_| format!("Invalid seconds in '{}'", s))?;
            Ok(hrs * 3600.0 + mins * 60.0 + secs)
        }
        _ => Err(format!("Invalid timestamp '{}'", s)),
    }
    .and_then(|v| {
        if v.is_finite() && v >= 0.0 {
            Ok(v)
        } else {
            Err(format!("Timestamp must be non-negative: '{}'", s))
        }
    })
}

fn parse_clip_range(raw: &str) -> Result<(f32, f32), String> {
    let (a, b) = raw
        .split_once('-')
        .or_else(|| raw.split_once(".."))
        .ok_or_else(|| format!("Invalid clip range '{}' (expected START-END, e.g. 0:15-0:45)", raw))?;
    let start = parse_timestamp(a)?;
    let end = parse_timestamp(b)?;
    if end <= start + 0.1 {
        return Err("Clip end time must be at least 0.1s after start time".to_string());
    }
    Ok((start, end))
}

fn format_mmss_tag(secs: f32) -> String {
    let s = secs.max(0.0).round() as u32;
    format!("{:02}-{:02}", s / 60, s % 60)
}

fn emit_jsonl<T: Serialize>(value: &T) {
    if let Ok(line) = serde_json::to_string(value) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{}", line);
        let _ = out.flush();
    }
}

fn read_stdin_all() -> Result<String, String> {
    let mut buf = String::new();
    io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("Failed reading stdin: {}", e))?;
    Ok(buf)
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    if let Some(cmd) = cli.command {
        return match cmd {
            Commands::Completions { shell } => {
                let mut cmd = Cli::command();
                let mut buf = Vec::new();
                generate(shell, &mut cmd, "bad", &mut buf);
                let _ = io::stdout().write_all(&buf);
                ExitCode::SUCCESS
            }
            Commands::Detect { inputs, json } => run_detect(inputs, json),
            Commands::Info { urls, json } => run_info(urls, json).await,
            Commands::Convert {
                input,
                format,
                output,
                normalize,
                trim_silence,
                sample_rate,
                json,
                print_path,
            } => {
                run_local_transform(
                    input,
                    format,
                    output,
                    normalize,
                    trim_silence,
                    sample_rate.into(),
                    None,
                    json,
                    print_path,
                )
                .await
            }
            Commands::Clip {
                input,
                start,
                end,
                format,
                output,
                normalize,
                sample_rate,
                json,
                print_path,
            } => {
                if end <= start + 0.1 {
                    eprintln!("error: --end must be at least 0.1s greater than --start");
                    return ExitCode::from(2);
                }
                run_local_transform(
                    input,
                    format,
                    output,
                    normalize,
                    false,
                    sample_rate.into(),
                    Some((start, end)),
                    json,
                    print_path,
                )
                .await
            }
        };
    }

    run_download(cli).await
}

fn run_detect(inputs: Vec<String>, as_json: bool) -> ExitCode {
    let raw = if inputs.is_empty() || (inputs.len() == 1 && inputs[0] == "-") {
        match read_stdin_all() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: {}", e);
                return ExitCode::FAILURE;
            }
        }
    } else {
        inputs.join("\n")
    };

    let detected = parse_batch_input(&raw, &[]);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&detected).unwrap_or_else(|_| "[]".into())
        );
    } else {
        for item in &detected {
            println!("{}\t{}", item.platform.folder_name(), item.url);
        }
    }
    if detected.is_empty() {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

async fn run_info(urls: Vec<String>, as_json: bool) -> ExitCode {
    let client = match build_http_client() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::FAILURE;
        }
    };

    let mut results = Vec::new();
    let mut had_err = false;
    for raw in urls {
        let cleaned = clean_url(&raw);
        match fetch_link_preview(&client, &cleaned).await {
            Some(preview) => {
                if !as_json {
                    println!("platform: {}", preview.platform.folder_name());
                    println!("title:    {}", preview.title);
                    if let Some(a) = &preview.author {
                        println!("author:   {}", a);
                    }
                    if let Some(t) = &preview.thumbnail {
                        println!("thumb:    {}", t);
                    }
                    println!("url:      {}", preview.url);
                    println!();
                }
                results.push(preview);
            }
            None => {
                had_err = true;
                eprintln!("error: unable to resolve metadata for {}", cleaned);
            }
        }
    }

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".into())
        );
    }

    if had_err && results.is_empty() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_local_transform(
    input: PathBuf,
    format: AudioFormat,
    output: Option<PathBuf>,
    normalize: bool,
    trim_silence: bool,
    sample_rate: SampleRateMode,
    clip_range: Option<(f32, f32)>,
    as_json: bool,
    print_path: bool,
) -> ExitCode {
    if !input.is_file() {
        eprintln!("error: input file not found: {}", input.display());
        return ExitCode::from(2);
    }

    let src_ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio".to_string());

    let dest_path = match output {
        Some(p) if p.is_dir() => {
            let name = match clip_range {
                Some((s, e)) => format!("{} (clip {}_{})", stem, format_mmss_tag(s), format_mmss_tag(e)),
                None => stem.clone(),
            };
            resolve_output_file(&p, &name, format.extension(), DuplicateMode::Rename).0
        }
        Some(p) => {
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            p
        }
        None => {
            let parent = input.parent().unwrap_or_else(|| Path::new("."));
            let name = match clip_range {
                Some((s, e)) => format!("{} (clip {}_{})", stem, format_mmss_tag(s), format_mmss_tag(e)),
                None => stem.clone(),
            };
            resolve_output_file(parent, &name, format.extension(), DuplicateMode::Rename).0
        }
    };

    let mut meta = read_local_metadata(&input, None);
    if clip_range.is_some() {
        if let Some(t) = meta.title {
            meta.title = Some(format!("{} (Clip)", t));
        }
    }

    let cancel = CancellationToken::new();
    let opts = TranscodeOptions {
        format,
        normalize_volume: normalize,
        trim_silence,
        sample_rate,
        clip_range,
    };

    match transcode_input_streaming(
        AudioInput::ReadOnlyFile {
            path: input.clone(),
            ext: src_ext,
        },
        &dest_path,
        opts,
        Some(meta),
        cancel,
        |_| {},
    )
    .await
    {
        Ok(res) => {
            let out_str = dest_path.to_string_lossy().to_string();
            if as_json {
                let rec = LocalTransformRecord {
                    ok: true,
                    input_path: input.to_string_lossy().to_string(),
                    output_path: out_str,
                    format,
                    duration_secs: res.duration_secs,
                    sample_rate: res.sample_rate,
                    file_size_bytes: res.file_size_bytes,
                    lufs: res.lufs,
                    true_peak_db: res.true_peak_db,
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rec).unwrap_or_else(|_| "{}".into())
                );
            } else if print_path {
                println!("{}", out_str);
            } else {
                eprintln!(
                    "done: {} ({:.2}s, {} Hz, {:.1} LUFS, {:.1} dBTP, {} bytes)",
                    out_str,
                    res.duration_secs,
                    res.sample_rate,
                    res.lufs,
                    res.true_peak_db,
                    res.file_size_bytes
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::FAILURE
        }
    }
}

async fn run_download(cli: Cli) -> ExitCode {
    let mut raw_chunks: Vec<String> = cli.urls.clone();
    if let Some(ref bf) = cli.batch_file {
        let text = if bf == "-" {
            match read_stdin_all() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {}", e);
                    return ExitCode::from(2);
                }
            }
        } else {
            match fs::read_to_string(bf) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: failed reading batch file '{}': {}", bf, e);
                    return ExitCode::from(2);
                }
            }
        };
        raw_chunks.push(text);
    }

    if raw_chunks.is_empty() {
        let _ = Cli::command().print_help();
        eprintln!();
        return ExitCode::from(2);
    }

    let combined = raw_chunks.join("\n");
    let detected = parse_batch_input(&combined, &[]);
    let urls: Vec<(String, Platform)> = if detected.is_empty() {
        cli.urls
            .iter()
            .map(|u| {
                let c = clean_url(u);
                let p = detect_platform(&c);
                (c, p)
            })
            .collect()
    } else {
        detected.into_iter().map(|d| (d.url, d.platform)).collect()
    };

    if urls.is_empty() {
        eprintln!("error: no URLs found in input");
        return ExitCode::from(2);
    }

    let base_dir = cli.output.clone().unwrap_or_else(default_output_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        eprintln!("error: cannot create output directory {}: {}", base_dir.display(), e);
        return ExitCode::FAILURE;
    }

    let client = match build_http_client() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::FAILURE;
        }
    };

    let cancel = CancellationToken::new();
    let cancel_sig = cancel.clone();
    let base_cleanup = base_dir.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cancel_sig.cancel();
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            sweep_stale_temp_and_part_files(Some(&base_cleanup));
        }
    });

    let concurrency = cli.jobs.clamp(1, 8);
    let cpu_workers = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 4))
        .unwrap_or(2);
    let encode_sem = Arc::new(Semaphore::new(cpu_workers));

    let settings = AppSettings {
        output_dir: base_dir.to_string_lossy().to_string(),
        default_format: cli.format,
        concurrency,
        normalize_volume: cli.normalize,
        trim_silence: cli.trim_silence,
        sample_rate: cli.sample_rate.into(),
        duplicate_mode: cli.if_exists.into(),
        filename_template: cli.naming.into(),
        glass_mode: GlassMode::Clear,
        theme_mode: ThemeMode::Auto,
        clipboard_watch: false,
        minimize_to_tray: false,
        prefer_opus: cli.prefer_opus,
    };

    let total_items = urls.len();
    let quiet = cli.quiet || cli.print_path || cli.json || cli.jsonl;
    let jsonl = cli.jsonl;
    let flat = cli.flat;
    let no_error_logs = cli.no_error_logs;
    let clip_opt = cli.clip;
    let format = cli.format;

    let records: Vec<DownloadRecord> = futures_util::stream::iter(urls.into_iter().enumerate())
        .map(|(idx, (url, platform))| {
            let client = client.clone();
            let base_dir = base_dir.clone();
            let settings = settings.clone();
            let encode_sem = encode_sem.clone();
            let cancel = cancel.clone();

            async move {
                if cancel.is_cancelled() {
                    return DownloadRecord {
                        ok: false,
                        url,
                        platform,
                        format,
                        title: None,
                        output_path: None,
                        duration_secs: None,
                        file_size_bytes: None,
                        lufs: None,
                        true_peak_db: None,
                        source_info: None,
                        skipped: false,
                        tracks: None,
                        error: Some("Cancelled".into()),
                        error_log_path: None,
                    };
                }

                if jsonl {
                    emit_jsonl(&serde_json::json!({
                        "event": "start",
                        "index": idx + 1,
                        "total": total_items,
                        "url": url,
                        "platform": platform.folder_name(),
                        "format": format,
                    }));
                } else if !quiet {
                    eprintln!(
                        "[{}/{}] {} ({}) -> {}",
                        idx + 1,
                        total_items,
                        platform.folder_name(),
                        format.display_label(),
                        url
                    );
                }

                let target_dir = if flat {
                    base_dir.clone()
                } else {
                    match downloaded_dir_for(&base_dir, platform) {
                        Ok(d) => d,
                        Err(e) => {
                            return DownloadRecord {
                                ok: false,
                                url,
                                platform,
                                format,
                                title: None,
                                output_path: None,
                                duration_secs: None,
                                file_size_bytes: None,
                                lufs: None,
                                true_peak_db: None,
                                source_info: None,
                                skipped: false,
                                tracks: None,
                                error: Some(e),
                                error_log_path: None,
                            };
                        }
                    }
                };

                let last_pct = Arc::new(AtomicU64::new(999));
                let url_cb = url.clone();
                let on_progress = move |u: bad_core::models::ProgressUpdate| {
                    let pct = u.progress.round().clamp(0.0, 100.0) as u64;
                    let prev = last_pct.load(Ordering::Relaxed);
                    if prev != 999 && pct < 100 && pct.abs_diff(prev) < 5 {
                        return;
                    }
                    last_pct.store(pct, Ordering::Relaxed);

                    if jsonl {
                        emit_jsonl(&serde_json::json!({
                            "event": "progress",
                            "index": idx + 1,
                            "url": url_cb,
                            "status": u.status,
                            "percent": u.progress,
                            "title": u.title,
                            "detail": u.detail,
                            "speed_bps": u.speed_bps,
                            "downloaded_bytes": u.downloaded_bytes,
                            "total_bytes": u.total_bytes,
                        }));
                    } else if !quiet {
                        let speed = u
                            .speed_bps
                            .map(|b| format!(" ({:.1} MB/s)", b as f64 / (1024.0 * 1024.0)))
                            .unwrap_or_default();
                        eprintln!("  [{}/{}] {:>3}% {}{}", idx + 1, total_items, pct, u.detail, speed);
                    }
                };

                match download_for_platform(
                    &client,
                    platform,
                    &url,
                    &target_dir,
                    format,
                    &settings,
                    &encode_sem,
                    &cancel,
                    on_progress,
                )
                .await
                {
                    Ok(mut res) => {
                        // Optional post-download clip segment
                        if let Some((start_s, end_s)) = clip_opt {
                            if res.output_path.is_file() {
                                let src_ext = res
                                    .output_path
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .unwrap_or("")
                                    .to_ascii_lowercase();
                                let stem = res
                                    .output_path
                                    .file_stem()
                                    .map(|s| s.to_string_lossy().to_string())
                                    .unwrap_or_else(|| "audio".to_string());
                                let parent = res.output_path.parent().unwrap_or(&target_dir);
                                let clip_name = format!(
                                    "{} (clip {}_{})",
                                    stem,
                                    format_mmss_tag(start_s),
                                    format_mmss_tag(end_s)
                                );
                                let (clip_dest, _) = resolve_output_file(
                                    parent,
                                    &clip_name,
                                    format.extension(),
                                    DuplicateMode::Rename,
                                );
                                let orig_path = res.output_path.clone();
                                let meta = read_local_metadata(&orig_path, Some(&res.title));
                                match transcode_input_streaming(
                                    AudioInput::ReadOnlyFile {
                                        path: orig_path.clone(),
                                        ext: src_ext,
                                    },
                                    &clip_dest,
                                    TranscodeOptions {
                                        format,
                                        normalize_volume: false,
                                        trim_silence: false,
                                        sample_rate: SampleRateMode::Original,
                                        clip_range: Some((start_s, end_s)),
                                    },
                                    Some(meta),
                                    cancel.clone(),
                                    |_| {},
                                )
                                .await
                                {
                                    Ok(tr) => {
                                        let _ = fs::remove_file(&orig_path);
                                        res.output_path = clip_dest;
                                        res.duration_secs = Some(tr.duration_secs);
                                        res.file_size_bytes = Some(tr.file_size_bytes);
                                        res.lufs = Some(tr.lufs);
                                        res.true_peak_db = Some(tr.true_peak_db);
                                    }
                                    Err(e) => {
                                        eprintln!("  warning: clip failed ({}), keeping full track", e);
                                    }
                                }
                            }
                        }

                        let out_str = res.output_path.to_string_lossy().to_string();
                        if cli.print_path {
                            if let Some(ref tracks) = res.tracks {
                                for t in tracks {
                                    println!("{}", t.output_path);
                                }
                            } else {
                                println!("{}", out_str);
                            }
                        } else if jsonl {
                            emit_jsonl(&serde_json::json!({
                                "event": "done",
                                "index": idx + 1,
                                "url": url,
                                "platform": platform.folder_name(),
                                "format": format,
                                "title": res.title,
                                "output_path": out_str,
                                "duration_secs": res.duration_secs,
                                "file_size_bytes": res.file_size_bytes,
                                "lufs": res.lufs,
                                "true_peak_db": res.true_peak_db,
                                "skipped": res.skipped,
                            }));
                        } else if !quiet {
                            let lufs_tag = res
                                .lufs
                                .map(|l| format!(", {:.1} LUFS", l))
                                .unwrap_or_default();
                            eprintln!("  saved: {} ({}{})", out_str, res.title, lufs_tag);
                        }

                        DownloadRecord {
                            ok: true,
                            url,
                            platform,
                            format,
                            title: Some(res.title),
                            output_path: Some(out_str),
                            duration_secs: res.duration_secs,
                            file_size_bytes: res.file_size_bytes,
                            lufs: res.lufs,
                            true_peak_db: res.true_peak_db,
                            source_info: res.source_info,
                            skipped: res.skipped,
                            tracks: res.tracks,
                            error: None,
                            error_log_path: None,
                        }
                    }
                    Err(err_msg) => {
                        let log_path = if !no_error_logs && !cancel.is_cancelled() {
                            write_error_log(&base_dir, platform, &url, format, &err_msg)
                                .ok()
                                .map(|p| p.to_string_lossy().to_string())
                        } else {
                            None
                        };

                        if jsonl {
                            emit_jsonl(&serde_json::json!({
                                "event": "error",
                                "index": idx + 1,
                                "url": url,
                                "platform": platform.folder_name(),
                                "format": format,
                                "error": err_msg,
                                "error_log_path": log_path,
                            }));
                        } else if !quiet {
                            eprintln!("  failed: {} — {}", url, err_msg);
                            if let Some(ref lp) = log_path {
                                eprintln!("  log: {}", lp);
                            }
                        }

                        DownloadRecord {
                            ok: false,
                            url,
                            platform,
                            format,
                            title: None,
                            output_path: None,
                            duration_secs: None,
                            file_size_bytes: None,
                            lufs: None,
                            true_peak_db: None,
                            source_info: None,
                            skipped: false,
                            tracks: None,
                            error: Some(err_msg),
                            error_log_path: log_path,
                        }
                    }
                }
            }
        })
        .buffer_unordered(concurrency)
        .collect()
        .await;

    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&records).unwrap_or_else(|_| "[]".into())
        );
    }

    if cancel.is_cancelled() {
        return ExitCode::from(130);
    }

    let failed = records.iter().filter(|r| !r.ok).count();
    if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timestamps_and_clip_ranges() {
        assert!((parse_timestamp("15").unwrap() - 15.0).abs() < 0.001);
        assert!((parse_timestamp("1:30").unwrap() - 90.0).abs() < 0.001);
        assert!((parse_timestamp("01:02:03.5").unwrap() - 3723.5).abs() < 0.001);
        assert_eq!(parse_clip_range("0:15-0:45").unwrap(), (15.0, 45.0));
        assert_eq!(parse_clip_range("2.5..8.5").unwrap(), (2.5, 8.5));
        assert!(parse_clip_range("20-10").is_err());
    }

    #[test]
    fn parses_format_aliases() {
        assert_eq!(parse_format("wav").unwrap(), AudioFormat::Wav);
        assert_eq!(parse_format("128k").unwrap(), AudioFormat::Mp3128);
        assert_eq!(parse_format("mp3").unwrap(), AudioFormat::Mp3320);
        assert_eq!(parse_format("320k").unwrap(), AudioFormat::Mp3320);
        assert_eq!(parse_format("ogg").unwrap(), AudioFormat::Ogg);
        assert!(parse_format("flac").is_err());
    }
}
