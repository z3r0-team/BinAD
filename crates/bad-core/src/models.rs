use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Youtube,
    Soundcloud,
    Bandcamp,
    Unknown,
}

impl Platform {
    pub fn folder_name(&self) -> &'static str {
        match self {
            Platform::Youtube => "youtube",
            Platform::Soundcloud => "soundcloud",
            Platform::Bandcamp => "bandcamp",
            Platform::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioFormat {
    #[serde(rename = "wav")]
    Wav,
    #[serde(rename = "mp3_128", alias = "mp3128")]
    Mp3128,
    #[serde(rename = "mp3_320", alias = "mp3320")]
    Mp3320,
    #[serde(rename = "ogg")]
    Ogg,
}

impl AudioFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            AudioFormat::Wav => "wav",
            AudioFormat::Mp3128 | AudioFormat::Mp3320 => "mp3",
            AudioFormat::Ogg => "ogg",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            AudioFormat::Wav => "WAV",
            AudioFormat::Mp3128 => "MP3 128k",
            AudioFormat::Mp3320 => "MP3 320k",
            AudioFormat::Ogg => "OGG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateMode {
    #[default]
    Rename,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FilenameTemplate {
    #[default]
    ArtistTitle,
    TitleOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlassMode {
    #[default]
    Clear,
    Balanced,
    Solid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SampleRateMode {
    #[default]
    Original,
    #[serde(rename = "hz_44100")]
    Hz44100,
    #[serde(rename = "hz_48000")]
    Hz48000,
}

impl SampleRateMode {
    pub fn target_hz(&self) -> Option<u32> {
        match self {
            SampleRateMode::Original => None,
            SampleRateMode::Hz44100 => Some(44_100),
            SampleRateMode::Hz48000 => Some(48_000),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Detecting,
    Downloading,
    Converting,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedLink {
    pub url: String,
    pub platform: Platform,
    pub supported: bool,
    #[serde(default)]
    pub already_downloaded_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub platform: Platform,
    pub title: String,
    pub author: Option<String>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackEntry {
    pub title: String,
    pub output_path: String,
    pub duration_secs: Option<f32>,
    pub file_size_bytes: Option<u64>,
    pub waveform: Option<Vec<u8>>,
    pub lufs: Option<f32>,
    pub true_peak_db: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadJob {
    pub id: String,
    pub url: String,
    pub platform: Platform,
    pub format: AudioFormat,
    pub status: JobStatus,
    pub progress: f32,
    pub title: Option<String>,
    pub detail: String,
    pub engine: Option<String>,
    pub source_info: Option<String>,
    pub artwork_url: Option<String>,
    pub ambient_rgb: Option<[u8; 3]>,
    pub waveform: Option<Vec<u8>>,
    pub duration_secs: Option<f32>,
    pub file_size_bytes: Option<u64>,
    #[serde(default)]
    pub lufs: Option<f32>,
    #[serde(default)]
    pub true_peak_db: Option<f32>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<u64>,
    pub output_path: Option<String>,
    #[serde(default)]
    pub preview_path: Option<String>,
    #[serde(default)]
    pub tracks: Option<Vec<TrackEntry>>,
    pub error_log_path: Option<String>,
    pub error_summary: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub output_dir: String,
    pub default_format: AudioFormat,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default)]
    pub normalize_volume: bool,
    #[serde(default)]
    pub trim_silence: bool,
    #[serde(default)]
    pub sample_rate: SampleRateMode,
    #[serde(default)]
    pub duplicate_mode: DuplicateMode,
    #[serde(default)]
    pub filename_template: FilenameTemplate,
    #[serde(default)]
    pub glass_mode: GlassMode,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default)]
    pub clipboard_watch: bool,
    #[serde(default)]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub prefer_opus: bool,
}

fn default_concurrency() -> usize {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueRequest {
    pub urls: Vec<String>,
    pub format: AudioFormat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipExportRequest {
    pub source_path: String,
    pub start_secs: f32,
    pub end_secs: f32,
    pub format: AudioFormat,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReconvertRequest {
    pub source_path: String,
    pub format: AudioFormat,
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub status: JobStatus,
    pub progress: f32,
    pub title: Option<String>,
    pub detail: String,
    pub artwork_url: Option<String>,
    pub ambient_rgb: Option<[u8; 3]>,
    pub source_info: Option<String>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<u64>,
}

impl ProgressUpdate {
    pub fn simple(status: JobStatus, progress: f32, title: Option<String>, detail: String) -> Self {
        Self {
            status,
            progress,
            title,
            detail,
            artwork_url: None,
            ambient_rgb: None,
            source_info: None,
            downloaded_bytes: None,
            total_bytes: None,
            speed_bps: None,
        }
    }
}
