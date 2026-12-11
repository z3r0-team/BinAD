<div align="center">

<img src="docs/assets/banner.jpg" alt="B(IN)ATCH AUDIO DOWNLOADER" width="100%" />

<br />

# BinAD

**B(IN)ATCH AUDIO DOWNLOADER**

Standalone Rust + Tauri v2 desktop audio downloader for YouTube, SoundCloud, and Bandcamp.

[![Release](https://img.shields.io/github/v/release/z3r0-team/BinAD?style=flat-square&color=0071e3)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-1f2328?style=flat-square)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Rust](https://img.shields.io/badge/rust-2021-dea584?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/github/license/z3r0-team/BinAD?style=flat-square)](LICENSE)

[Download MSI (v2.1.0)](https://github.com/z3r0-team/BinAD/releases/latest) &nbsp;&middot;&nbsp; [Visual Walkthrough](#interface--visual-walkthrough) &nbsp;&middot;&nbsp; [Architecture](#architecture) &nbsp;&middot;&nbsp; [Build from Source](#build-from-source) &nbsp;&middot;&nbsp; [Credits](#credits--attribution)

</div>

---

## Overview

**BinAD** (`B(IN)ATCH AUDIO DOWNLOADER`) is a self-contained Windows desktop application that downloads, processes, tags, and previews audio from **YouTube**, **SoundCloud**, and **Bandcamp** without shipping external binaries (`yt-dlp`, `ffmpeg`, `deno`, Python, or Node.js).

### Origin & Porting Note

The extractor behavior and protocol workflows in this project originate from **[yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp)** and were ported into a native Rust codebase using **[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything)**, then extended with dedicated SoundCloud and Bandcamp extractors, an in-process audio/DSP pipeline, and a Tauri v2 desktop interface.

---

## Interface & Visual Walkthrough

### 1. Multi-Platform Batch Detection, oEmbed Preview & Duplicate Guard
Paste one or multiple URLs (or drop a `.txt` / `.csv` / `.m3u` file). Tracking parameters are stripped automatically, platform counts and instant oEmbed metadata previews appear below the composer, and previously downloaded links are flagged before starting.

<p align="center">
  <img src="docs/assets/preview-batch-preview.png" alt="Multi-Platform Batch Detection, oEmbed Preview, and Duplicate Guard" width="880" />
</p>

### 2. Live Batch Queue & Floating 96-Bar Waveform Player (Light Acrylic)
Track real-time aggregate throughput (`MB/s` and ETA) across concurrent jobs, inspect loudness readouts (`LUFS`), and play or scrub any completed file directly in the floating HiDPI `<canvas>` waveform dock via the local HTTP `206` Range protocol.

<p align="center">
  <img src="docs/assets/preview-light.png" alt="Live Batch Queue and Floating 96-Bar Waveform Player Dock" width="880" />
</p>

### 3. Interactive Clip & Export Studio (Dark Acrylic)
Toggle the scissors control on the player dock to reveal draggable Start/End trim handles directly over the 96-bar waveform, preview the segment, and export a trimmed clip to `WAV`, `MP3 128k`, `MP3 320k`, or `OGG` without touching the original file.

<p align="center">
  <img src="docs/assets/preview-dark.png" alt="Dark Acrylic Mode with Interactive Clip and Export Studio" width="880" />
</p>

### 4. Album Tracklist Drawer & Frosted Context Menu
Expand downloaded albums or playlists to play and reveal individual tracks. Right-click any item to copy the real audio file (`CF_HDROP` — paste directly with `Ctrl+V` into Discord, Explorer, or DAWs), re-convert locally between formats without re-downloading, or copy the source link.

<p align="center">
  <img src="docs/assets/preview-tracklist-menu.png" alt="Expandable Album Tracklist Drawer and Custom Right-Click Context Menu" width="880" />
</p>

### 5. Preferences — Glass Opacity, Appearance & Studio Audio DSP
Switch Acrylic translucency (`Clear` / `Balanced` / `Solid`), sync OS light/dark appearance live, tune parallel workers (`1–4`), pick target sample rate (`Original` / `44.1 kHz` / `48 kHz`), and enable ITU-R BS.1770-4 loudness normalization (`-14 LUFS`, `-1 dBTP`), silence trimming, clipboard watch, or tray minimize.

<p align="center">
  <img src="docs/assets/preview-preferences.png" alt="Preferences Popover — Glass Opacity, Appearance, and Audio DSP Controls" width="880" />
</p>

---

## Capabilities

### Extractors & Queue
- **Automatic platform & batch detection** — accepts single URLs, multi-line paste, or dropped `.txt` / `.csv` / `.m3u` files; strips tracking query parameters (`si`, `utm_*`, `fbclid`, etc.) and flags items already in history.
- **YouTube** — InnerTube multi-client chain (`VISIONOS` → `IOS_PRODUCER` → `ANDROID_VR` → `IOS`) with 6-hour disk-cached `visitorData`, ranged parallel chunk download (`1 MiB` segments), and playlist batch support.
- **SoundCloud** — automatic `client_id` discovery (6-hour disk cache), parallel 6-worker HLS fMP4/AAC assembly in memory, progressive fallback, and playlist/set resolution.
- **Bandcamp** — direct `data-tralbum` track and album resolution, parallel album downloading, graceful skip of stream-locked tracks, and direct MP3 128k pass-through when no DSP transform is requested.
- **Albums & playlists** — downloaded into dedicated subfolders with an ordered UTF-8 `.m3u8` playlist and an expandable in-app tracklist drawer.

### Audio Engine & Formats

| Output Format | Encoder | Metadata & Artwork | Notes |
| :--- | :--- | :--- | :--- |
| `WAV` | `hound` (16-bit PCM) | RIFF `LIST/INFO` (`INAM`, `IART`, `IPRD`, `ICRD`) | TPDF dithering |
| `MP3 128k` | `mp3lame-encoder` / Pass-through | ID3v2.3 + cover JPEG (up to `1000x1000`) | Zero re-encode pass-through when source is 128k MP3 and DSP is off |
| `MP3 320k` | `mp3lame-encoder` (CBR 320) | ID3v2.3 + cover JPEG (up to `1000x1000`) | LAME high quality |
| `OGG` | `vorbis-enc` (VBR q0.6) | Vorbis comments + `METADATA_BLOCK_PICTURE` | Pure Rust encoder |

Optional in-pipeline DSP (all performed in-process):
- **Loudness normalization** — ITU-R BS.1770-4 / EBU R128 gated measurement targeting `-14.0 LUFS` with a `-1.0 dBTP` soft-limited ceiling.
- **SIMD inner loops** — runtime-dispatched x86_64 AVX2 peak detection and gain scaling with scalar fallback.
- **Resampling** — synchronous FFT resampling (`Original`, `44.1 kHz`, `48 kHz`) via `rubato`.
- **Silence trim** — strips leading/trailing silence (`-54 dBFS` threshold) with a 10 ms anti-click micro-fade.
- **Local post-processing** — re-convert downloaded files locally between formats or export trimmed clips directly from the waveform dock without modifying the original file.

### Desktop Interface
- **Native Acrylic frosted window** with `Clear` / `Balanced` / `Solid` glass levels, `Auto` / `Light` / `Dark` OS theme sync, and Windows 11 DWM rounded corners.
- **Floating player dock** backed by a custom `binatch-audio://` HTTP `206 Partial Content` Range protocol, 96-bar HiDPI `<canvas>` waveform, hover time tooltip, interactive Clip & Export handles, and Windows SMTC (`navigator.mediaSession`) controls.
- **OS integration** — `CF_HDROP` audio file copy (right-click → *Copy Audio File* → `Ctrl+V` into Discord, Explorer, or DAWs), taskbar progress bar, system tray minimize, and graceful shutdown cleanup of `.part` / temp files.

---

## Architecture

```text
  URL / Batch Input
         │
         ▼
  detector.rs        Strip tracking params, classify platform, check duplicates, oEmbed preview
         │
         ▼
  youtube.rs / soundcloud.rs / bandcamp.rs
         │           Resolve stream metadata + spawn parallel artwork fetch (artwork.rs)
         ▼
  net.rs             Memory-first fetch (<24 MiB kept in RAM, 1 MiB Range chunks; spills if >=24 MiB)
         │
         ▼
  audio.rs + dsp.rs  Symphonia / Opus decode ─▶ EBU R128 + AVX2 ─▶ Rubato FFT ─▶ WAV / LAME / Vorbis
         │           Write atomically to .<name>.<id>.part, rename on completion
         ▼
  Documents\B(IN)ATCH AUDIO DOWNLOADER\
    ├── downloaded\<youtube | soundcloud | bandcamp>\
    └── not_downloaded\<youtube | soundcloud | bandcamp>\*.txt
```

### Module Layout

```text
.
├── src-tauri/
│   ├── src/
│   │   ├── lib.rs          # Tauri v2 IPC commands, binatch-audio HTTP 206 protocol, tray, tests
│   │   ├── downloader.rs   # Decoupled network (1-4) & adaptive CPU encoder (2-4) pools
│   │   ├── detector.rs     # URL parser, sanitizer, duplicate check, oEmbed preview
│   │   ├── youtube.rs      # InnerTube client chain, visitorData cache, playlist resolver
│   │   ├── soundcloud.rs   # Dynamic client_id cache, parallel 6-worker HLS, set resolver
│   │   ├── bandcamp.rs     # data-tralbum extractor, parallel album worker
│   │   ├── net.rs          # Memory-first ranged downloader with disk spill
│   │   ├── audio.rs        # Streaming decode, resample, encode, pass-through, tagging
│   │   ├── dsp.rs          # AVX2 SIMD peak/gain, ITU-R BS.1770-4 meter, TPDF dither, waveform
│   │   ├── artwork.rs      # Cover resize (max 1000x1000 JPEG) & ambient RGB extraction
│   │   ├── storage.rs      # Config, history, 6h session cache, .m3u8 writer, error logs
│   │   ├── win32.rs        # Windows-gated DWM rounded corners, Acrylic, CF_HDROP clipboard
│   │   └── models.rs       # Shared serde domain types
│   ├── redist/             # Uninstaller script (+ local MSVC CRT DLLs for standalone MSI)
│   ├── icons/              # Multi-size application icons
│   ├── Cargo.toml
│   └── tauri.conf.json
└── ui/
    ├── index.html          # Frameless shell, composer, queue, floating dock, context menu
    ├── styles.css          # Glass tokens, layout, elastic window transitions
    ├── app.js              # Queue reconciliation, HiDPI canvas waveform, clip studio, SMTC
    ├── fonts/              # Local variable fonts (Plus Jakarta Sans, Inter, Geist, JetBrains Mono)
    └── icons/              # Official Phosphor Icons & Simple Icons SVG sprite
```

---

## Installation (Windows 10 / 11 x64)

1. Download `B.IN.ATCH.AUDIO.DOWNLOADER_2.1.0_x64_en-US.msi` from [Releases](https://github.com/z3r0-team/BinAD/releases/latest).
2. Run the installer. WebView2 Evergreen Bootstrapper and the MSVC runtime DLLs are embedded in the MSI.
3. Launch **B(IN)ATCH AUDIO DOWNLOADER** from the Start Menu.

### Uninstall

Use Windows **Settings → Apps → Installed apps**, or run `Uninstall B(IN)ATCH AUDIO DOWNLOADER.cmd` inside the installation directory. Existing downloads in `Documents\B(IN)ATCH AUDIO DOWNLOADER` are never deleted.

### Runtime Configuration & Logs

| Path | Purpose |
| :--- | :--- |
| `%APPDATA%\com.binnn.binatch\settings.json` | Persisted preferences |
| `%APPDATA%\com.binnn.binatch\history.json` | Recent queue history (up to 100 entries) |
| `%APPDATA%\com.binnn.binatch\session_cache.json` | 6-hour YouTube `visitorData` & SoundCloud `client_id` cache |
| `%APPDATA%\com.binnn.binatch\clients.json` | Optional override list for YouTube InnerTube client profiles |
| `Documents\B(IN)ATCH AUDIO DOWNLOADER\not_downloaded\<platform>\` | Plain key-value error logs for failed downloads |

---

## Build from Source

### Requirements

- **Rust** (`stable-x86_64-pc-windows-msvc`)
- **Visual Studio 2022 C++ Build Tools** + **Windows SDK**
- **Tauri CLI v2** (`cargo install tauri-cli --version "^2"`)

### Build & Test

```powershell
# Run unit tests (SIMD, EBU R128 LUFS, TPDF dither, URL detector, serde)
cd src-tauri
cargo test --lib

# Optional: run live end-to-end tests against YouTube, SoundCloud, and Bandcamp
cargo test --lib live_end_to_end -- --ignored --nocapture

# Build release binary and Windows MSI installer
cd ..
cargo tauri build --bundles msi
```

> If you are packaging a universal MSI for machines that may not have the Visual C++ Redistributable installed, copy `vcruntime140.dll`, `vcruntime140_1.dll`, and `msvcp140.dll` into `src-tauri/redist/` before running `cargo tauri build`.

---

## Credits & Attribution

- **Author:** Developed with love by **BINNN**
- **Bug Reports:** Discord `@biinyourbae`
- **Support:** https://sociabuzz.com/biinyourbae/tribe

### Upstream & Open-Source Acknowledgments
- **[yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp)** — original extractor source and protocol reference ported into this application.
- **[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything)** — Rust porting workflow used to convert and structure the Rust implementation.
- **Audio & UI crates / assets:** `tauri`, `symphonia`, `rubato`, `opus-decoder`, `mp3lame-encoder`, `vorbis-enc`, `hound`, `id3`, `Phosphor Icons`, `Simple Icons`.

---

## License

Released under the [MIT License](LICENSE).
