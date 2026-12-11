use base64::Engine as _;
use id3::frame::{Picture, PictureType};
use id3::TagLike;
use mp3lame_encoder::{Bitrate, Builder, DualPcm, FlushNoGap, Quality};
use opus_decoder::OpusDecoder;
use rubato::{FftFixedIn, Resampler};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Cursor, Seek, SeekFrom, Write};
use std::num::{NonZeroU32, NonZeroU8};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL, CODEC_TYPE_OPUS};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tokio_util::sync::CancellationToken;
use vorbis_enc::{BitrateManagementStrategy, EncoderBuilder};

use crate::artwork::ProcessedArtwork;
use crate::dsp::{
    apply_gain_in_place, compute_lufs_normalization_gain, float_to_i16_fast, peak_abs, soft_limit,
    EbuR128Meter, TpdfDither, WaveformCollector, WAVEFORM_BARS,
};
use crate::models::{AudioFormat, SampleRateMode};

#[derive(Clone)]
pub struct TrackMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub artwork: Option<ProcessedArtwork>,
}

/// Memory-first input source: keeps tracks <24 MB in RAM (zero %TEMP% I/O & zero Defender scan delay),
/// automatically spilling larger files (long podcasts/mixes) to a temporary file.
pub enum AudioInput {
    InMemory { bytes: Vec<u8>, ext: String },
    TempFile { path: PathBuf, ext: String },
    /// Existing local file (e.g. for local re-convert or clip export) — never deleted on cleanup.
    ReadOnlyFile { path: PathBuf, ext: String },
}

impl AudioInput {
    pub fn ext(&self) -> &str {
        match self {
            AudioInput::InMemory { ext, .. } => ext,
            AudioInput::TempFile { ext, .. } => ext,
            AudioInput::ReadOnlyFile { ext, .. } => ext,
        }
    }

    pub fn cleanup(self) {
        if let AudioInput::TempFile { path, .. } = self {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Debug, Clone)]
pub struct TranscodeOptions {
    pub format: AudioFormat,
    pub normalize_volume: bool,
    pub trim_silence: bool,
    pub sample_rate: SampleRateMode,
    /// Optional clip range (start_secs, end_secs) for interactive Waveform Clip & Export
    pub clip_range: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct TranscodeResult {
    pub duration_secs: f32,
    pub sample_rate: u32,
    pub file_size_bytes: u64,
    pub waveform: Vec<u8>,
    pub lufs: f32,
    pub true_peak_db: f32,
    pub pass_through: bool,
}

enum PacketDecoder {
    Symphonia(Box<dyn Decoder>),
    Opus {
        decoder: OpusDecoder,
        channels: usize,
        buf: Vec<f32>,
    },
}

struct OpenedInput {
    format_reader: Box<dyn FormatReader>,
    decoder: PacketDecoder,
    track_id: u32,
    sample_rate: u32,
    channels: usize,
    total_frames: Option<u64>,
}

fn open_source(input: &AudioInput) -> Result<OpenedInput, String> {
    let media_source: Box<dyn MediaSource> = match input {
        AudioInput::InMemory { bytes, .. } => Box::new(Cursor::new(bytes.clone())),
        AudioInput::TempFile { path, .. } | AudioInput::ReadOnlyFile { path, .. } => {
            let file = File::open(path)
                .map_err(|e| format!("Failed opening audio file {}: {}", path.display(), e))?;
            Box::new(file)
        }
    };

    let mss = MediaSourceStream::new(media_source, Default::default());
    let mut hint = Hint::new();
    let ext = input.ext();
    if !ext.is_empty() {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Unsupported or invalid audio stream: {}", e))?;

    let format_reader = probed.format;
    let track = format_reader
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "No decodable audio track found in stream".to_string())?;

    let track_id = track.id;
    let params = track.codec_params.clone();
    let total_frames = params.n_frames;

    if params.codec == CODEC_TYPE_OPUS {
        let channels = params.channels.map(|c| c.count().clamp(1, 2)).unwrap_or(2);
        let opus = OpusDecoder::new(48_000, channels)
            .map_err(|e| format!("Failed initializing Opus decoder: {:?}", e))?;
        return Ok(OpenedInput {
            format_reader,
            decoder: PacketDecoder::Opus {
                decoder: opus,
                channels,
                buf: vec![0.0f32; 5760 * channels],
            },
            track_id,
            sample_rate: 48_000,
            channels,
            total_frames,
        });
    }

    let decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| format!("Unsupported audio codec: {}", e))?;
    let sample_rate = params.sample_rate.unwrap_or(44_100);
    let channels = params.channels.map(|c| c.count().max(1)).unwrap_or(2);

    Ok(OpenedInput {
        format_reader,
        decoder: PacketDecoder::Symphonia(decoder),
        track_id,
        sample_rate,
        channels,
        total_frames,
    })
}

fn decode_next_chunk(
    input: &mut OpenedInput,
    sample_buf: &mut Option<SampleBuffer<f32>>,
    out_interleaved: &mut Vec<f32>,
) -> Result<Option<(usize, u32, usize)>, String> {
    out_interleaved.clear();

    loop {
        let packet = match input.format_reader.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                return Ok(None);
            }
            Err(SymphoniaError::ResetRequired) => {
                match &mut input.decoder {
                    PacketDecoder::Symphonia(d) => d.reset(),
                    PacketDecoder::Opus { decoder, .. } => decoder.reset(),
                }
                continue;
            }
            Err(_) => return Ok(None),
        };

        if packet.track_id() != input.track_id {
            continue;
        }

        match &mut input.decoder {
            PacketDecoder::Opus {
                decoder,
                channels,
                buf,
            } => {
                let data = &packet.data;
                if data.is_empty() {
                    continue;
                }
                match decoder.decode_float(data, buf, false) {
                    Ok(frames) if frames > 0 => {
                        let ch = *channels;
                        out_interleaved.extend_from_slice(&buf[..frames * ch]);
                        return Ok(Some((frames, 48_000, ch)));
                    }
                    _ => continue,
                }
            }
            PacketDecoder::Symphonia(decoder) => match decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let sr = spec.rate;
                    let src_ch = spec.channels.count().max(1);
                    let frames = decoded.frames();
                    if frames == 0 {
                        continue;
                    }

                    let cap = decoded.capacity() as u64;
                    if sample_buf
                        .as_ref()
                        .map(|b| b.capacity() < frames * src_ch)
                        .unwrap_or(true)
                    {
                        *sample_buf = Some(SampleBuffer::<f32>::new(cap, spec));
                    }
                    let buf = sample_buf.as_mut().unwrap();
                    buf.copy_interleaved_ref(decoded);
                    let slice = buf.samples();

                    if src_ch > 2 {
                        out_interleaved.reserve(frames * 2);
                        for f in 0..frames {
                            out_interleaved.push(slice[f * src_ch]);
                            out_interleaved.push(slice[f * src_ch + 1]);
                        }
                        return Ok(Some((frames, sr, 2)));
                    } else {
                        out_interleaved.extend_from_slice(slice);
                        return Ok(Some((frames, sr, src_ch)));
                    }
                }
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(None);
                }
                Err(_) => return Ok(None),
            },
        }
    }
}

/// Analysis pass used when loudness normalization, silence trimming, or pass-through MP3 metering is needed.
struct AnalysisSummary {
    lufs: f32,
    true_peak_db: f32,
    peak_linear: f32,
    total_frames: u64,
    first_non_silent_frame: u64,
    last_non_silent_frame: u64,
    sample_rate: u32,
    waveform: Vec<u8>,
}

fn analyze_stream(
    input: &AudioInput,
    cancel: &CancellationToken,
) -> Result<AnalysisSummary, String> {
    let mut opened = open_source(input)?;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut chunk: Vec<f32> = Vec::with_capacity(16384);

    let mut meter: Option<EbuR128Meter> = None;
    let mut wf: Option<WaveformCollector> = None;
    let mut total_frames: u64 = 0;
    let mut first_active: Option<u64> = None;
    let mut last_active: u64 = 0;
    let mut sr_out = opened.sample_rate;

    // -54 dBFS silence threshold (~0.0020 linear)
    const SILENCE_THRESH: f32 = 0.0020;

    while let Some((frames, sr, ch)) = decode_next_chunk(&mut opened, &mut sample_buf, &mut chunk)? {
        if cancel.is_cancelled() {
            return Err("Cancelled by user".to_string());
        }
        sr_out = sr;
        if meter.is_none() {
            meter = Some(EbuR128Meter::new(sr, ch));
            wf = Some(WaveformCollector::new(sr));
        }
        if let Some(m) = meter.as_mut() {
            m.push(&chunk, ch);
        }
        if let Some(w) = wf.as_mut() {
            w.push(&chunk, ch);
        }

        if peak_abs(&chunk) > SILENCE_THRESH {
            if first_active.is_none() {
                // Find exact first frame above threshold
                for f in 0..frames {
                    let mut p = chunk[f * ch].abs();
                    if ch > 1 {
                        p = p.max(chunk[f * ch + 1].abs());
                    }
                    if p > SILENCE_THRESH {
                        first_active = Some(total_frames + f as u64);
                        break;
                    }
                }
            }
            for f in (0..frames).rev() {
                let mut p = chunk[f * ch].abs();
                if ch > 1 {
                    p = p.max(chunk[f * ch + 1].abs());
                }
                if p > SILENCE_THRESH {
                    last_active = total_frames + f as u64 + 1;
                    break;
                }
            }
        }
        total_frames += frames as u64;
    }

    let metrics = meter
        .map(|m| m.finish())
        .unwrap_or(crate::dsp::LoudnessMetrics {
            integrated_lufs: -14.0,
            true_peak_db: -1.0,
            peak_linear: 0.5,
        });
    let waveform = wf
        .map(|w| w.finish())
        .unwrap_or_else(|| vec![22; WAVEFORM_BARS]);

    Ok(AnalysisSummary {
        lufs: metrics.integrated_lufs,
        true_peak_db: metrics.true_peak_db,
        peak_linear: metrics.peak_linear,
        total_frames,
        first_non_silent_frame: first_active.unwrap_or(0),
        last_non_silent_frame: if last_active > 0 {
            last_active
        } else {
            total_frames
        },
        sample_rate: sr_out,
        waveform,
    })
}

/// Studio-quality synchronous FFT resampler adapter (rubato 0.16) feeding planar chunks.
struct StreamResampler {
    resampler: FftFixedIn<f32>,
    channels: usize,
    chunk_size: usize,
    pending: Vec<Vec<f32>>,
    out_interleaved: Vec<f32>,
}

impl StreamResampler {
    fn new(in_rate: u32, out_rate: u32, channels: usize) -> Result<Self, String> {
        let ch = channels.clamp(1, 2);
        let chunk_size = 1024;
        let resampler = FftFixedIn::<f32>::new(in_rate as usize, out_rate as usize, chunk_size, 2, ch)
            .map_err(|e| format!("Failed initializing studio resampler ({}->{}Hz): {}", in_rate, out_rate, e))?;
        Ok(Self {
            resampler,
            channels: ch,
            chunk_size,
            pending: vec![Vec::with_capacity(chunk_size * 4); ch],
            out_interleaved: Vec::with_capacity(chunk_size * 4 * ch),
        })
    }

    fn process_interleaved(
        &mut self,
        input: &[f32],
        src_ch: usize,
    ) -> Result<&[f32], String> {
        self.out_interleaved.clear();
        let frames = input.len() / src_ch.max(1);
        for f in 0..frames {
            for c in 0..self.channels {
                self.pending[c].push(input[f * src_ch + c.min(src_ch - 1)]);
            }
        }

        while self.pending[0].len() >= self.chunk_size {
            let mut block: Vec<Vec<f32>> = Vec::with_capacity(self.channels);
            for c in 0..self.channels {
                let tail = self.pending[c].split_off(self.chunk_size);
                let head = std::mem::replace(&mut self.pending[c], tail);
                block.push(head);
            }
            let out = self
                .resampler
                .process(&block, None)
                .map_err(|e| format!("Resampler error: {}", e))?;
            let out_frames = out[0].len();
            self.out_interleaved.reserve(out_frames * self.channels);
            for f in 0..out_frames {
                for ch_vec in &out {
                    self.out_interleaved.push(ch_vec[f]);
                }
            }
        }
        Ok(&self.out_interleaved)
    }

    fn flush(&mut self) -> Result<&[f32], String> {
        self.out_interleaved.clear();
        if self.pending[0].is_empty() {
            return Ok(&self.out_interleaved);
        }
        let rem = std::mem::replace(&mut self.pending, vec![Vec::new(); self.channels]);
        if let Ok(out) = self.resampler.process_partial(Some(&rem), None) {
            let out_frames = out.first().map(|v| v.len()).unwrap_or(0);
            for f in 0..out_frames {
                for ch_vec in &out {
                    self.out_interleaved.push(ch_vec[f]);
                }
            }
        }
        Ok(&self.out_interleaved)
    }
}

enum StreamingEncoder {
    Wav {
        writer: hound::WavWriter<BufWriter<File>>,
        dither: TpdfDither,
    },
    Mp3 {
        encoder: mp3lame_encoder::Encoder,
        writer: BufWriter<File>,
        left: Vec<i16>,
        right: Vec<i16>,
        out_buf: Vec<u8>,
    },
    Ogg {
        encoder: vorbis_enc::Encoder<BufWriter<File>>,
        channels: usize,
        left: Vec<f32>,
        right: Vec<f32>,
    },
}

fn build_vorbis_picture_block(art: &ProcessedArtwork) -> String {
    let mime = b"image/jpeg";
    let desc = b"Cover";
    let mut block = Vec::with_capacity(32 + mime.len() + desc.len() + art.jpeg_bytes.len());
    block.extend_from_slice(&3u32.to_be_bytes());
    block.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    block.extend_from_slice(mime);
    block.extend_from_slice(&(desc.len() as u32).to_be_bytes());
    block.extend_from_slice(desc);
    block.extend_from_slice(&art.width.to_be_bytes());
    block.extend_from_slice(&art.height.to_be_bytes());
    block.extend_from_slice(&24u32.to_be_bytes());
    block.extend_from_slice(&0u32.to_be_bytes());
    block.extend_from_slice(&(art.jpeg_bytes.len() as u32).to_be_bytes());
    block.extend_from_slice(&art.jpeg_bytes);
    base64::engine::general_purpose::STANDARD.encode(&block)
}

fn write_id3_tags(path: &Path, meta: &TrackMetadata) {
    let mut tag = id3::Tag::new();
    if let Some(t) = &meta.title {
        if !t.trim().is_empty() {
            tag.set_title(t.trim());
        }
    }
    if let Some(a) = &meta.artist {
        if !a.trim().is_empty() {
            tag.set_artist(a.trim());
        }
    }
    if let Some(al) = &meta.album {
        if !al.trim().is_empty() {
            tag.set_album(al.trim());
        }
    }
    if let Some(y) = &meta.year {
        if let Ok(yr) = y.trim().parse::<i32>() {
            tag.set_year(yr);
        }
    }
    if let Some(art) = &meta.artwork {
        tag.add_frame(Picture {
            mime_type: "image/jpeg".to_string(),
            picture_type: PictureType::CoverFront,
            description: "Cover".to_string(),
            data: art.jpeg_bytes.clone(),
        });
    }
    let _ = tag.write_to_path(path, id3::Version::Id3v23);
}

impl StreamingEncoder {
    fn create(
        path: &Path,
        format: AudioFormat,
        sample_rate: u32,
        channels: usize,
        meta: Option<&TrackMetadata>,
    ) -> Result<Self, String> {
        let ch = channels.clamp(1, 2);
        match format {
            AudioFormat::Wav => {
                let spec = hound::WavSpec {
                    channels: ch as u16,
                    sample_rate,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                let writer = hound::WavWriter::create(path, spec)
                    .map_err(|e| format!("Failed creating WAV file: {}", e))?;
                Ok(StreamingEncoder::Wav {
                    writer,
                    dither: TpdfDither::new(),
                })
            }
            AudioFormat::Mp3128 | AudioFormat::Mp3320 => {
                let brate = if format == AudioFormat::Mp3128 {
                    Bitrate::Kbps128
                } else {
                    Bitrate::Kbps320
                };
                let mut builder = Builder::new()
                    .ok_or_else(|| "Failed initializing LAME MP3 encoder".to_string())?;
                builder
                    .set_num_channels(ch as u8)
                    .map_err(|e| format!("LAME channels error: {:?}", e))?;
                builder
                    .set_sample_rate(sample_rate)
                    .map_err(|e| format!("LAME sample rate error: {:?}", e))?;
                builder
                    .set_brate(brate)
                    .map_err(|e| format!("LAME bitrate error: {:?}", e))?;
                builder
                    .set_quality(Quality::Good)
                    .map_err(|e| format!("LAME quality error: {:?}", e))?;
                let encoder = builder
                    .build()
                    .map_err(|e| format!("LAME build error: {:?}", e))?;
                let file = File::create(path)
                    .map_err(|e| format!("Failed creating MP3 file: {}", e))?;
                Ok(StreamingEncoder::Mp3 {
                    encoder,
                    writer: BufWriter::with_capacity(64 * 1024, file),
                    left: Vec::with_capacity(8192),
                    right: Vec::with_capacity(8192),
                    out_buf: Vec::with_capacity(32 * 1024),
                })
            }
            AudioFormat::Ogg => {
                let rate = NonZeroU32::new(sample_rate)
                    .ok_or_else(|| "Invalid sample rate (0)".to_string())?;
                let nch = NonZeroU8::new(ch as u8)
                    .ok_or_else(|| "Invalid channel count (0)".to_string())?;
                let file = File::create(path)
                    .map_err(|e| format!("Failed creating OGG file: {}", e))?;
                let writer = BufWriter::with_capacity(64 * 1024, file);
                let mut builder = EncoderBuilder::new(rate, nch, writer)
                    .bitrate_management_strategy(BitrateManagementStrategy::QualityVbr {
                        target_quality: 0.6,
                    });
                if let Some(m) = meta {
                    if let Some(t) = &m.title {
                        if !t.trim().is_empty() {
                            builder = builder.comment_tag("TITLE", t.trim());
                        }
                    }
                    if let Some(a) = &m.artist {
                        if !a.trim().is_empty() {
                            builder = builder.comment_tag("ARTIST", a.trim());
                        }
                    }
                    if let Some(al) = &m.album {
                        if !al.trim().is_empty() {
                            builder = builder.comment_tag("ALBUM", al.trim());
                        }
                    }
                    if let Some(y) = &m.year {
                        if !y.trim().is_empty() {
                            builder = builder.comment_tag("DATE", y.trim());
                        }
                    }
                    if let Some(art) = &m.artwork {
                        let b64 = build_vorbis_picture_block(art);
                        builder = builder.comment_tag("METADATA_BLOCK_PICTURE", &b64);
                    }
                }
                let encoder = builder
                    .build()
                    .map_err(|e| format!("Failed initializing Vorbis encoder: {:?}", e))?;
                Ok(StreamingEncoder::Ogg {
                    encoder,
                    channels: ch,
                    left: Vec::with_capacity(4096),
                    right: Vec::with_capacity(4096),
                })
            }
        }
    }

    fn write_samples(&mut self, samples: &[f32], src_channels: usize) -> Result<(), String> {
        let frames = samples.len() / src_channels.max(1);
        if frames == 0 {
            return Ok(());
        }

        match self {
            StreamingEncoder::Wav { writer, dither } => {
                let target_ch = writer.spec().channels as usize;
                if src_channels == target_ch {
                    for &s in samples {
                        writer
                            .write_sample(dither.quantize_i16(s))
                            .map_err(|e| format!("WAV write error: {}", e))?;
                    }
                } else if src_channels == 1 && target_ch == 2 {
                    for &s in samples {
                        let v = dither.quantize_i16(s);
                        writer.write_sample(v).map_err(|e| format!("WAV write error: {}", e))?;
                        writer.write_sample(v).map_err(|e| format!("WAV write error: {}", e))?;
                    }
                } else {
                    for f in 0..frames {
                        let m = 0.5 * (samples[f * src_channels] + samples[f * src_channels + 1]);
                        writer
                            .write_sample(dither.quantize_i16(m))
                            .map_err(|e| format!("WAV write error: {}", e))?;
                    }
                }
                Ok(())
            }
            StreamingEncoder::Mp3 {
                encoder,
                writer,
                left,
                right,
                out_buf,
            } => {
                left.clear();
                right.clear();
                if src_channels == 1 {
                    for &s in samples {
                        let v = float_to_i16_fast(s);
                        left.push(v);
                        right.push(v);
                    }
                } else {
                    for f in 0..frames {
                        left.push(float_to_i16_fast(samples[f * src_channels]));
                        right.push(float_to_i16_fast(samples[f * src_channels + 1]));
                    }
                }
                let input = DualPcm {
                    left: &left[..frames],
                    right: &right[..frames],
                };
                out_buf.clear();
                let req = mp3lame_encoder::max_required_buffer_size(frames);
                out_buf.reserve(req);
                let written = encoder
                    .encode(input, out_buf.spare_capacity_mut())
                    .map_err(|e| format!("LAME encode error: {:?}", e))?;
                unsafe {
                    out_buf.set_len(written);
                }
                if written > 0 {
                    writer
                        .write_all(&out_buf[..written])
                        .map_err(|e| format!("MP3 write error: {}", e))?;
                }
                Ok(())
            }
            StreamingEncoder::Ogg {
                encoder,
                channels,
                left,
                right,
            } => {
                if *channels == 1 {
                    left.clear();
                    if src_channels == 1 {
                        for &s in samples {
                            left.push(soft_limit(s));
                        }
                    } else {
                        for f in 0..frames {
                            let m = 0.5 * (samples[f * src_channels] + samples[f * src_channels + 1]);
                            left.push(soft_limit(m));
                        }
                    }
                    encoder
                        .encode_audio_block([&left[..frames]])
                        .map_err(|e| format!("OGG encode error: {:?}", e))?;
                } else {
                    left.clear();
                    right.clear();
                    if src_channels == 1 {
                        for &s in samples {
                            let v = soft_limit(s);
                            left.push(v);
                            right.push(v);
                        }
                    } else {
                        for f in 0..frames {
                            left.push(soft_limit(samples[f * src_channels]));
                            right.push(soft_limit(samples[f * src_channels + 1]));
                        }
                    }
                    encoder
                        .encode_audio_block([&left[..frames], &right[..frames]])
                        .map_err(|e| format!("OGG encode error: {:?}", e))?;
                }
                Ok(())
            }
        }
    }

    fn finish(self, path: &Path, meta: Option<&TrackMetadata>) -> Result<(), String> {
        match self {
            StreamingEncoder::Wav { writer, .. } => {
                writer
                    .finalize()
                    .map_err(|e| format!("Failed finalizing WAV file: {}", e))?;
                if let Some(m) = meta {
                    let _ = append_wav_info_chunk(path, m);
                }
                Ok(())
            }
            StreamingEncoder::Mp3 {
                mut encoder,
                mut writer,
                mut out_buf,
                ..
            } => {
                out_buf.clear();
                out_buf.reserve(8192);
                let flushed = encoder
                    .flush::<FlushNoGap>(out_buf.spare_capacity_mut())
                    .map_err(|e| format!("LAME flush error: {:?}", e))?;
                unsafe {
                    out_buf.set_len(flushed);
                }
                if flushed > 0 {
                    writer
                        .write_all(&out_buf[..flushed])
                        .map_err(|e| format!("MP3 flush write error: {}", e))?;
                }
                writer
                    .flush()
                    .map_err(|e| format!("MP3 buffer flush error: {}", e))?;
                drop(writer);
                if let Some(m) = meta {
                    write_id3_tags(path, m);
                }
                Ok(())
            }
            StreamingEncoder::Ogg { encoder, .. } => {
                let mut writer = encoder
                    .finish()
                    .map_err(|e| format!("Failed finalizing OGG file: {:?}", e))?;
                writer
                    .flush()
                    .map_err(|e| format!("Failed flushing OGG file: {}", e))?;
                Ok(())
            }
        }
    }
}

fn append_wav_info_chunk(path: &Path, meta: &TrackMetadata) -> Result<(), String> {
    let mut subchunks: Vec<u8> = Vec::new();
    let push_field = |buf: &mut Vec<u8>, tag: &[u8; 4], val: &Option<String>| {
        if let Some(s) = val {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return;
            }
            let mut bytes = trimmed.as_bytes().to_vec();
            bytes.push(0);
            buf.extend_from_slice(tag);
            buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            buf.extend_from_slice(&bytes);
            if bytes.len() % 2 == 1 {
                buf.push(0);
            }
        }
    };

    push_field(&mut subchunks, b"INAM", &meta.title);
    push_field(&mut subchunks, b"IART", &meta.artist);
    push_field(&mut subchunks, b"IPRD", &meta.album);
    push_field(&mut subchunks, b"ICRD", &meta.year);

    if subchunks.is_empty() {
        return Ok(());
    }

    let mut list_chunk = Vec::with_capacity(12 + subchunks.len());
    list_chunk.extend_from_slice(b"LIST");
    list_chunk.extend_from_slice(&((4 + subchunks.len()) as u32).to_le_bytes());
    list_chunk.extend_from_slice(b"INFO");
    list_chunk.extend_from_slice(&subchunks);

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("Failed opening WAV for INFO tags: {}", e))?;

    let end_pos = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("Seek WAV end failed: {}", e))?;
    if end_pos % 2 == 1 {
        file.write_all(&[0]).ok();
    }
    file.write_all(&list_chunk)
        .map_err(|e| format!("Write WAV INFO failed: {}", e))?;

    let new_total = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("Seek WAV end failed: {}", e))?;
    if new_total > 8 && new_total <= u32::MAX as u64 {
        let riff_size = (new_total - 8) as u32;
        file.seek(SeekFrom::Start(4))
            .map_err(|e| format!("Seek RIFF size failed: {}", e))?;
        file.write_all(&riff_size.to_le_bytes())
            .map_err(|e| format!("Patch RIFF size failed: {}", e))?;
    }
    file.flush().ok();
    Ok(())
}

fn make_part_path(final_path: &Path) -> PathBuf {
    let fname = final_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio".to_string());
    let part_name = format!(".{}.{}.part", fname, &uuid::Uuid::new_v4().to_string()[..8]);
    final_path.with_file_name(part_name)
}

pub async fn transcode_input_streaming<F>(
    input: AudioInput,
    output_path: &Path,
    opts: TranscodeOptions,
    meta: Option<TrackMetadata>,
    cancel: CancellationToken,
    on_encode_progress: F,
) -> Result<TranscodeResult, String>
where
    F: Fn(f32) + Send + Sync + 'static,
{
    let final_output = output_path.to_path_buf();

    tokio::task::spawn_blocking(move || {
        let part_path = make_part_path(&final_output);
        let result = run_streaming_pipeline(
            &input,
            &part_path,
            &opts,
            meta.as_ref(),
            &cancel,
            &on_encode_progress,
        );
        input.cleanup();

        match result {
            Ok(mut info) => {
                if cancel.is_cancelled() {
                    let _ = fs::remove_file(&part_path);
                    return Err("Cancelled by user".to_string());
                }
                if final_output.exists() {
                    let _ = fs::remove_file(&final_output);
                }
                fs::rename(&part_path, &final_output).map_err(|e| {
                    let _ = fs::remove_file(&part_path);
                    format!("Failed finalizing output file: {}", e)
                })?;
                info.file_size_bytes = fs::metadata(&final_output).map(|m| m.len()).unwrap_or(0);
                Ok(info)
            }
            Err(e) => {
                let _ = fs::remove_file(&part_path);
                Err(e)
            }
        }
    })
    .await
    .map_err(|e| format!("Audio conversion failed: {}", e))?
}

fn run_streaming_pipeline<F>(
    input: &AudioInput,
    part_path: &Path,
    opts: &TranscodeOptions,
    meta: Option<&TrackMetadata>,
    cancel: &CancellationToken,
    on_progress: &F,
) -> Result<TranscodeResult, String>
where
    F: Fn(f32),
{
    // Fast-path Smart Pass-Through: MP3 128k source -> MP3 128k target with no DSP changes!
    // Preserves 100% original MP3 frames with zero generational loss + adds ID3v2 cover art & 96-bar waveform.
    let can_passthrough = !matches!(input, AudioInput::ReadOnlyFile { .. })
        && input.ext().eq_ignore_ascii_case("mp3")
        && opts.format == AudioFormat::Mp3128
        && !opts.normalize_volume
        && !opts.trim_silence
        && opts.sample_rate == SampleRateMode::Original
        && opts.clip_range.is_none();

    if can_passthrough {
        on_progress(0.25);
        let summary = analyze_stream(input, cancel)?;
        on_progress(0.75);
        match input {
            AudioInput::InMemory { bytes, .. } => {
                fs::write(part_path, bytes)
                    .map_err(|e| format!("Failed writing MP3 pass-through: {}", e))?;
            }
            AudioInput::TempFile { path, .. } | AudioInput::ReadOnlyFile { path, .. } => {
                fs::copy(path, part_path)
                    .map_err(|e| format!("Failed copying MP3 pass-through: {}", e))?;
            }
        }
        if let Some(m) = meta {
            write_id3_tags(part_path, m);
        }
        on_progress(1.0);
        return Ok(TranscodeResult {
            duration_secs: summary.total_frames as f32 / summary.sample_rate.max(1) as f32,
            sample_rate: summary.sample_rate,
            file_size_bytes: 0,
            waveform: summary.waveform,
            lufs: summary.lufs,
            true_peak_db: summary.true_peak_db,
            pass_through: true,
        });
    }

    // Run ITU-R BS.1770-4 analysis pass when normalizing or trimming silence
    let analysis = if opts.normalize_volume || opts.trim_silence {
        Some(analyze_stream(input, cancel)?)
    } else {
        None
    };

    let gain = if opts.normalize_volume {
        if let Some(ref a) = analysis {
            compute_lufs_normalization_gain(
                &crate::dsp::LoudnessMetrics {
                    integrated_lufs: a.lufs,
                    true_peak_db: a.true_peak_db,
                    peak_linear: a.peak_linear,
                },
                -14.0,
            )
        } else {
            1.0
        }
    } else {
        1.0
    };

    let mut opened = open_source(input)?;
    let estimated_frames = opened.total_frames.or_else(|| {
        analysis
            .as_ref()
            .and_then(|a| (a.total_frames > 0).then_some(a.total_frames))
    });

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut chunk: Vec<f32> = Vec::with_capacity(16384);

    let mut encoder: Option<StreamingEncoder> = None;
    let mut resampler: Option<StreamResampler> = None;
    let mut waveform: Option<WaveformCollector> = None;
    let mut out_meter: Option<EbuR128Meter> = None;

    let mut out_sr = opened.sample_rate;
    let mut out_ch = opened.channels.clamp(1, 2);
    let mut src_frame_cursor: u64 = 0;
    let mut written_frames: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_millis(200);

    // Determine exact frame bounds [trim_start, trim_end) for Silence Trim or Clip Export
    let mut bounds_computed = false;
    let mut trim_start: u64 = 0;
    let mut trim_end: u64 = u64::MAX;
    let mut fade_frames: u64 = 0;

    while let Some((frames, sr, ch)) = decode_next_chunk(&mut opened, &mut sample_buf, &mut chunk)? {
        if cancel.is_cancelled() {
            return Err("Cancelled by user".to_string());
        }

        if !bounds_computed {
            bounds_computed = true;
            if let Some((cs, ce)) = opts.clip_range {
                trim_start = (cs.max(0.0) * sr as f32).round() as u64;
                trim_end = (ce.max(cs + 0.1) * sr as f32).round() as u64;
                fade_frames = (sr as u64 / 100).max(128); // 10ms anti-click micro-fade
            } else if opts.trim_silence {
                if let Some(ref a) = analysis {
                    let pad = (sr as u64 / 40).max(256); // keep 25ms natural breath margin
                    trim_start = a.first_non_silent_frame.saturating_sub(pad);
                    trim_end = (a.last_non_silent_frame + pad).min(a.total_frames);
                    if trim_end <= trim_start + sr as u64 / 4 {
                        trim_start = 0;
                        trim_end = u64::MAX;
                    } else {
                        fade_frames = (sr as u64 / 100).max(128); // 10ms anti-click fade
                    }
                }
            }
        }

        let chunk_start = src_frame_cursor;
        let chunk_end = src_frame_cursor + frames as u64;
        src_frame_cursor = chunk_end;

        if chunk_end <= trim_start {
            continue;
        }
        if chunk_start >= trim_end {
            break;
        }

        // Slice to exact [trim_start, trim_end)
        let lo = trim_start.saturating_sub(chunk_start) as usize;
        let hi = (trim_end.min(chunk_end) - chunk_start) as usize;
        if hi <= lo {
            continue;
        }
        let slice_mut = &mut chunk[lo * ch..hi * ch];
        let active_frames = hi - lo;

        // Apply SIMD gain scaling
        apply_gain_in_place(slice_mut, gain);

        // Apply 10ms micro fade-in / fade-out when trimming or clipping
        if fade_frames > 0 {
            let abs_start = chunk_start + lo as u64;
            for f in 0..active_frames {
                let pos = abs_start + f as u64;
                let mut env = 1.0f32;
                if pos < trim_start + fade_frames {
                    env *= (pos - trim_start) as f32 / fade_frames as f32;
                }
                if trim_end < u64::MAX && pos + fade_frames > trim_end {
                    env *= trim_end.saturating_sub(pos) as f32 / fade_frames as f32;
                }
                if env < 0.999 {
                    for c in 0..ch {
                        slice_mut[f * ch + c] *= env;
                    }
                }
            }
        }

        if encoder.is_none() {
            out_ch = ch.clamp(1, 2);
            out_sr = opts.sample_rate.target_hz().unwrap_or(sr);
            if out_sr != sr {
                resampler = Some(StreamResampler::new(sr, out_sr, out_ch)?);
            }
            encoder = Some(StreamingEncoder::create(
                part_path,
                opts.format,
                out_sr,
                out_ch,
                meta,
            )?);
            waveform = Some(WaveformCollector::new(out_sr));
            out_meter = Some(EbuR128Meter::new(out_sr, out_ch));
        }

        if let Some(rs) = resampler.as_mut() {
            let resampled = rs.process_interleaved(slice_mut, ch)?;
            if !resampled.is_empty() {
                if let Some(w) = waveform.as_mut() {
                    w.push(resampled, out_ch);
                }
                if let Some(m) = out_meter.as_mut() {
                    m.push(resampled, out_ch);
                }
                if let Some(enc) = encoder.as_mut() {
                    enc.write_samples(resampled, out_ch)?;
                }
                written_frames += (resampled.len() / out_ch) as u64;
            }
        } else {
            if let Some(w) = waveform.as_mut() {
                w.push(slice_mut, ch);
            }
            if let Some(m) = out_meter.as_mut() {
                m.push(slice_mut, ch);
            }
            if let Some(enc) = encoder.as_mut() {
                enc.write_samples(slice_mut, ch)?;
            }
            written_frames += active_frames as u64;
        }

        if last_emit.elapsed() >= Duration::from_millis(85) {
            if let Some(total) = estimated_frames {
                if total > 0 {
                    let denom = if trim_end < u64::MAX {
                        trim_end.saturating_sub(trim_start).max(1)
                    } else {
                        total
                    };
                    let num = src_frame_cursor.saturating_sub(trim_start);
                    on_progress((num as f32 / denom as f32).clamp(0.0, 0.99));
                }
            }
            last_emit = Instant::now();
        }
    }

    // Flush resampler tail if active
    if let Some(rs) = resampler.as_mut() {
        let tail = rs.flush()?;
        if !tail.is_empty() {
            if let Some(w) = waveform.as_mut() {
                w.push(tail, out_ch);
            }
            if let Some(m) = out_meter.as_mut() {
                m.push(tail, out_ch);
            }
            if let Some(enc) = encoder.as_mut() {
                enc.write_samples(tail, out_ch)?;
            }
            written_frames += (tail.len() / out_ch) as u64;
        }
    }

    let Some(enc) = encoder else {
        return Err("Decoded audio stream contained zero audio frames".to_string());
    };
    enc.finish(part_path, meta)?;
    on_progress(1.0);

    let metrics = out_meter
        .map(|m| m.finish())
        .unwrap_or(crate::dsp::LoudnessMetrics {
            integrated_lufs: -14.0,
            true_peak_db: -1.0,
            peak_linear: 0.5,
        });

    Ok(TranscodeResult {
        duration_secs: written_frames as f32 / out_sr.max(1) as f32,
        sample_rate: out_sr,
        file_size_bytes: 0,
        waveform: waveform
            .map(|w| w.finish())
            .unwrap_or_else(|| vec![22; WAVEFORM_BARS]),
        lufs: metrics.integrated_lufs,
        true_peak_db: metrics.true_peak_db,
        pass_through: false,
    })
}
