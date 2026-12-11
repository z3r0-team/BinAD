<div align="center">

<img src="docs/assets/banner.jpg" alt="BaD — Batch Audio Downloader" width="100%" />

<br />

# BaD

**Batch Audio Downloader**

One native Rust binary for YouTube, SoundCloud, and Bandcamp. Zero `yt-dlp`. Zero `ffmpeg`. Zero runtime bloat.

[![Release](https://img.shields.io/github/v/release/z3r0-team/BinAD?style=flat-square&color=0071e3)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-1f2328?style=flat-square)](https://github.com/z3r0-team/BinAD/releases/latest)
[![macOS](https://img.shields.io/badge/macOS-11%2B%20Apple%20Silicon%20%26%20Intel-1f2328?style=flat-square)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Android](https://img.shields.io/badge/Android-7%2B%20Universal%20APK-3ddc84?style=flat-square&logo=android&logoColor=white)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-2021-dea584?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/github/license/z3r0-team/BinAD?style=flat-square)](LICENSE)

[Download](https://github.com/z3r0-team/BinAD/releases/latest) &nbsp;&middot;&nbsp; [Visual Walkthrough](#visual-walkthrough) &nbsp;&middot;&nbsp; [Audio Engine](#audio-engine--formats) &nbsp;&middot;&nbsp; [Architecture](#architecture) &nbsp;&middot;&nbsp; [Build](#build-from-source) &nbsp;&middot;&nbsp; [Credits](#credits--attribution)

</div>

---

## Why BaD

Most audio downloaders wrap Python, `yt-dlp`, and a 120 MB `ffmpeg` binary behind Electron. **BaD** (`Batch Audio Downloader`) compiles the entire stack—HTTP extraction, parallel HLS/ranged transport, audio decoding, loudness DSP, resampling, encoding, tagging, and UI—into a single Rust + Tauri v2 application for **Windows**, **macOS**, and **Android**.

| Platform | Package | Architectures | Runtime Included |
| :--- | :--- | :--- | :--- |
| **Windows 10 / 11** | `.msi` Installer + `.cmd` Uninstaller | `x86_64` | WebView2 Bootstrapper + MSVC CRT |
| **macOS 11+** | `.dmg` Disk Image | Apple Silicon (`arm64`) & Intel (`x86_64`) | Native WKWebView + `NSVisualEffectView` |
| **Android 7+** | Universal `.apk` | `arm64-v8a` + `armeabi-v7a` | Native Android WebView + `MediaStore` |

### Origin & Porting Note

The extractor behavior and upstream protocol logic originate from **[yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp)** and were ported to native Rust using **[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything)**, then extended with dedicated SoundCloud and Bandcamp extractors, an in-process Rust DSP/encoding pipeline, and native Windows/macOS desktop integration.

---

## Visual Walkthrough

### 1. Multi-Platform Batch Input, oEmbed Preview & Duplicate Guard
Paste one or dozens of URLs—or drop a `.txt`, `.csv`, or `.m3u` file. Tracking parameters (`si`, `utm_*`, `fbclid`) are stripped automatically, instant oEmbed previews verify each track before queuing, and duplicates already in your library are flagged inline.

<p align="center">
  <img src="docs/assets/preview-batch-preview.png" alt="BaD Batch Detection, oEmbed Preview, and Duplicate Guard" width="880" />
</p>

### 2. Live Batch Queue & Floating 96-Bar Waveform Player (Light Glass)
Monitor aggregate download speed (`MB/s`), ETA, and measured track loudness (`LUFS`) across concurrent jobs. Click any completed track to stream and scrub instantly in the floating HiDPI `<canvas>` waveform dock backed by a local HTTP `206 Partial Content` Range protocol.

<p align="center">
  <img src="docs/assets/preview-light.png" alt="BaD Live Queue and Floating 96-Bar Waveform Player Dock" width="880" />
</p>

### 3. Interactive Waveform Clip & Export Studio (Dark Glass)
Toggle the scissors button on the player dock to drag Start/End trim handles directly on the 96-bar waveform, audition the selection, and export a clean micro-faded clip to `WAV`, `MP3 128k`, `MP3 320k`, or `OGG` without altering the original file.

<p align="center">
  <img src="docs/assets/preview-dark.png" alt="BaD Dark Glass with Interactive Clip and Export Studio" width="880" />
</p>

### 4. Album Tracklist Drawer & Frosted Context Menu
Albums and playlists save into dedicated folders with ordered `.m3u8` playlists and expand inline inside the queue. Right-click any card to copy the actual audio file onto the OS clipboard (`CF_HDROP` on Windows / `POSIX file` on macOS—press `Ctrl+V` or `Cmd+V` straight into Discord, Explorer/Finder, or a DAW), re-convert locally between formats without re-downloading, or copy the source link.

<p align="center">
  <img src="docs/assets/preview-tracklist-menu.png" alt="BaD Album Tracklist Drawer and Frosted Context Menu" width="880" />
</p>

### 5. Preferences — Glass Opacity, Appearance & Studio DSP
Switch frosted glass opacity (`Clear` / `Balanced` / `Solid`), follow OS Light/Dark mode live, adjust parallel workers (`1–4`), pick a target sample rate (`Original`, `44.1 kHz`, `48 kHz`), and toggle EBU R128 loudness normalization, silence trimming, clipboard watch, or tray minimize.

<p align="center">
  <img src="docs/assets/preview-preferences.png" alt="BaD Preferences — Glass Opacity, Appearance, and Audio DSP" width="880" />
</p>

---

## Audio Engine & Formats

| Format | Encoder | Tags & Artwork | Behavior |
| :--- | :--- | :--- | :--- |
| `WAV` | `hound` (16-bit PCM) | RIFF `LIST/INFO` (`INAM`, `IART`, `IPRD`, `ICRD`) | TPDF dithering |
| `MP3 128k` | `mp3lame-encoder` / Pass-through | ID3v2.3 + cover JPEG (up to `1000x1000`) | Zero-loss direct pass-through when source is 128k MP3 and DSP is off |
| `MP3 320k` | `mp3lame-encoder` (CBR 320) | ID3v2.3 + cover JPEG (up to `1000x1000`) | High-quality LAME encode |
| `OGG` | `vorbis-enc` (VBR q0.6) | Vorbis comments + `METADATA_BLOCK_PICTURE` | Pure Rust Vorbis encoder |

**In-process DSP & transport details:**
- **Memory-first transport** — streams under `24 MiB` stay entirely in RAM (`1 MiB` parallel HTTP Range chunks on YouTube; 6-worker parallel HLS fMP4/AAC assembly on SoundCloud), spilling cleanly to temp disk only for large mixes/podcasts.
- **Broadcast loudness mastering** — ITU-R BS.1770-4 / EBU R128 gated measurement targeting `-14.0 LUFS` with a `-1.0 dBTP` soft-limited ceiling.
- **SIMD & resampling** — runtime-dispatched x86_64 AVX2 peak/gain loops (with clean scalar path on Apple Silicon ARM64), `rubato` synchronous FFT resampling (`44.1 / 48 kHz`), and `-54 dBFS` silence trimming with 10 ms anti-click fades.
- **Atomic file writes** — encodes to `.<name>.<id>.part` and renames on completion; stale partials are swept on startup and graceful shutdown.

---

## Architecture

```text
  URL / Batch Input
         │
         ▼
  detector.rs        Sanitize tracking params, classify platform, duplicate guard, oEmbed preview
         │
         ▼
  youtube.rs / soundcloud.rs / bandcamp.rs
         │           Resolve stream metadata (6h disk-cached tokens) + parallel artwork fetch
         ▼
  net.rs             Memory-first fetch (<24 MiB RAM, 1 MiB Range chunks / 6-worker HLS)
         │
         ▼
  audio.rs + dsp.rs  Symphonia / Opus ─▶ AVX2 + EBU R128 ─▶ Rubato FFT ─▶ WAV / LAME / Vorbis
         │           Atomic .part write ─▶ Final output + .m3u8 playlist (albums/playlists)
         ▼
  Documents/BaD/
    ├── downloaded/<youtube | soundcloud | bandcamp>/
    └── not_downloaded/<youtube | soundcloud | bandcamp>/*.txt
```

<details>
<summary><strong>Repository Module Layout</strong></summary>

```text
.
├── .github/workflows/
│   └── release.yml         # Cross-platform CI/CD: tests + macOS (arm64/x64 DMG) + Windows (x64 MSI)
├── src-tauri/
│   ├── src/
│   │   ├── lib.rs          # Tauri v2 IPC, bad-audio:// HTTP 206 Range protocol, tray, tests
│   │   ├── platform.rs     # Windows (Acrylic, DWM, CF_HDROP) & macOS (Vibrancy, osascript clipboard)
│   │   ├── downloader.rs   # Decoupled network (1-4) & adaptive CPU encoder (2-4) pools
│   │   ├── detector.rs     # URL parser, sanitizer, duplicate guard, oEmbed preview
│   │   ├── youtube.rs      # InnerTube client chain, visitorData cache, playlist resolver
│   │   ├── soundcloud.rs   # Dynamic client_id cache, parallel 6-worker HLS, set resolver
│   │   ├── bandcamp.rs     # data-tralbum parser, parallel album worker
│   │   ├── net.rs          # Memory-first ranged downloader with disk spill
│   │   ├── audio.rs        # Streaming decode, resample, encode, pass-through, tagging
│   │   ├── dsp.rs          # AVX2 SIMD peak/gain, ITU-R BS.1770-4 meter, TPDF dither, waveform
│   │   ├── artwork.rs      # Cover resize (max 1000x1000 JPEG) & ambient RGB extraction
│   │   ├── storage.rs      # Settings, history, 6h session cache, .m3u8 writer, error logs
│   │   └── models.rs       # Shared serde domain types
│   ├── redist/             # Windows uninstaller script (+ MSVC CRT DLLs during MSI packaging)
│   ├── icons/              # Multi-size .ico, .icns, and PNG icons
│   ├── tauri.conf.json
│   ├── tauri.windows.conf.json
│   └── tauri.macos.conf.json
└── ui/
    ├── index.html          # Frameless adaptive Windows/macOS shell, player dock, clip studio
    ├── styles.css          # Clear/Balanced/Solid glass tokens, elastic transitions
    ├── app.js              # Queue reconciliation, HiDPI canvas waveform, SMTC, macOS ergonomics
    ├── fonts/              # Bundled variable fonts (Plus Jakarta Sans, Inter, Geist, JetBrains Mono)
    └── icons/              # Official Phosphor Icons & Simple Icons SVG sprite
```

</details>

---

## Installation

Grab the latest binary from **[Releases](https://github.com/z3r0-team/BinAD/releases/latest)**:

### Windows 10 / 11 (x64)
1. Run `BaD_<version>_x64_en-US.msi`. WebView2 Bootstrapper and MSVC runtime DLLs are bundled.
2. To uninstall while keeping `Documents\BaD` intact, use **Settings → Apps** or run `Uninstall BaD.cmd`.

### macOS 11+ (Apple Silicon & Intel)
1. Open `BaD_<version>_aarch64.dmg` (M1–M4) or `BaD_<version>_x64.dmg` (Intel) and drag **BaD.app** to **Applications**.
2. Because open-source builds are unsigned, if macOS Gatekeeper blocks the first launch, run once in Terminal:
   ```bash
   xattr -cr /Applications/BaD.app
   ```

### Android 7+ (Universal APK — `arm64-v8a` & `armeabi-v7a`)
1. Download `BaD_<version>_universal.apk` and tap to install (enable **Install unknown apps** if prompted).
2. Downloaded tracks are exported automatically to **`Download/BaD/downloaded/<platform>/`** (and error logs to **`Download/BaD/not_downloaded/<platform>/`**) via Android `MediaStore`—no invasive storage permissions required on Android 10–15.

### Runtime Configuration & Logs

| Data | Windows | macOS | Android |
| :--- | :--- | :--- | :--- |
| **Settings & Cache** | `%APPDATA%\com.binnn.bad\` | `~/Library/Application Support/com.binnn.bad/` | App internal storage |
| **Downloads** | `Documents\BaD\downloaded\<platform>\` | `~/Documents/BaD/downloaded/<platform>/` | `Download/BaD/downloaded/<platform>/` |
| **Error Logs** | `Documents\BaD\not_downloaded\<platform>\` | `~/Documents/BaD/not_downloaded/<platform>/` | `Download/BaD/not_downloaded/<platform>/` |

You can optionally drop a custom `clients.json` into the config directory to override YouTube InnerTube client profiles without rebuilding.

---

## Build from Source

### Prerequisites
- **Rust** stable toolchain (`rustup` / `cargo`)
- **Tauri CLI v2** (`cargo install tauri-cli --version "^2"`)
- **Windows:** Visual Studio 2022 C++ Build Tools + Windows SDK
- **macOS:** Xcode Command Line Tools (`xcode-select --install`)

### Commands

```bash
# Run unit tests (SIMD, EBU R128 LUFS, TPDF dither, detector, serde)
cd src-tauri
cargo test --lib

# Optional: run live end-to-end tests against YouTube, SoundCloud, and Bandcamp
cargo test --lib live_end_to_end -- --ignored --nocapture

# Build native installer (MSI on Windows, DMG on macOS)
cd ..
cargo tauri build --bundles msi   # Windows
cargo tauri build --bundles dmg   # macOS
```

---

## Credits & Attribution

- **Author:** Developed with love by **BINNN**
- **Bug Reports:** Discord `@biinyourbae`
- **Support:** https://sociabuzz.com/biinyourbae/tribe

### Upstream Acknowledgments
- **[yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp)** — original extractor source and protocol reference ported into this project.
- **[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything)** — Rust porting workflow used to convert and structure the Rust codebase.
- **Core open-source crates & assets:** `tauri`, `window-vibrancy`, `symphonia`, `rubato`, `opus-decoder`, `mp3lame-encoder`, `vorbis-enc`, `hound`, `id3`, `Phosphor Icons`, `Simple Icons`.

---

## License

Released under the [MIT License](LICENSE).
