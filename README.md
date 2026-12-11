<div align="center">

<img src="docs/assets/banner.jpg" alt="BaD — Batch Audio Downloader" width="100%" />

<br />

# BaD

**Batch Audio Downloader**

One native Rust engine for YouTube, SoundCloud, and Bandcamp — Desktop GUI, Android APK, and Universal `bad` CLI. Zero `yt-dlp`. Zero `ffmpeg`. Zero runtime bloat.

[![Release](https://img.shields.io/github/v/release/z3r0-team/BinAD?style=flat-square&color=0071e3)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011%20MSI-1f2328?style=flat-square)](https://github.com/z3r0-team/BinAD/releases/latest)
[![macOS](https://img.shields.io/badge/macOS-11%2B%20DMG%20%26%20CLI-1f2328?style=flat-square)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Linux](https://img.shields.io/badge/Linux-x86__64%20%26%20ARM64%20CLI-1f2328?style=flat-square&logo=linux&logoColor=white)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Android](https://img.shields.io/badge/Android-7%2B%20Universal%20APK-3ddc84?style=flat-square&logo=android&logoColor=white)](https://github.com/z3r0-team/BinAD/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-2021-dea584?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/github/license/z3r0-team/BinAD?style=flat-square)](LICENSE)

[Download](https://github.com/z3r0-team/BinAD/releases/latest) &nbsp;&middot;&nbsp; [CLI (`bad`)](#universal-cli-bad) &nbsp;&middot;&nbsp; [Visual Walkthrough](#visual-walkthrough) &nbsp;&middot;&nbsp; [Audio Engine](#audio-engine--formats) &nbsp;&middot;&nbsp; [Architecture](#architecture) &nbsp;&middot;&nbsp; [Build](#build-from-source) &nbsp;&middot;&nbsp; [Credits](#credits--attribution)

</div>

---

## Why BaD

Most audio downloaders wrap Python, `yt-dlp`, and a 120 MB `ffmpeg` binary behind Electron. **BaD** (`Batch Audio Downloader`) compiles the entire stack—HTTP extraction, parallel HLS/ranged transport, audio decoding, loudness DSP, resampling, encoding, tagging, UI, and a scriptable `bad` CLI—from one shared Rust workspace (`bad-core`).

| Platform | Deliverable | Architectures | Notes |
| :--- | :--- | :--- | :--- |
| **Windows 10 / 11** | `.msi` Installer + `.cmd` Uninstaller | `x86_64` | Bundles WebView2 Bootstrapper, MSVC CRT & `bad.exe` CLI |
| **macOS 11+** | `.dmg` App + Universal `bad` CLI (`.tar.gz`) | Apple Silicon (`arm64`) & Intel (`x86_64`) | Native WKWebView + `NSVisualEffectView`; fat `lipo` CLI |
| **Linux** | Standalone `bad` CLI (`.tar.gz`) | `x86_64` (static musl) & `aarch64` | Zero shared-library requirements on `x86_64` |
| **Android 7+** | Universal `.apk` | `arm64-v8a` + `armeabi-v7a` | Native Android WebView + `MediaStore` (`Download/BaD/`) |

### Origin & Porting Note

The extractor behavior and upstream protocol logic originate from **[yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp)** and were ported to native Rust using **[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything)**, then extended with dedicated SoundCloud and Bandcamp extractors, an in-process Rust DSP/encoding pipeline, cross-platform desktop/mobile apps, and the `bad` CLI.

---

## Universal CLI (`bad`)

`bad` exposes the exact same native Rust extraction, DSP, and transcoding engine for terminal workflows, Discord/Telegram bots, CI scripts, and shell pipelines—keeping human progress strictly on `stderr` and structured machine output (`--jsonl`, `--json`, `--print-path`) cleanly on `stdout`.

### Quick Examples

```bash
# Single track (default MP3 320k -> Documents/BaD/downloaded/<platform>/)
bad "https://youtu.be/jNQXAC9IVRw"

# High-res WAV into a flat folder with broadcast loudness & silence trim
bad "https://c418.bandcamp.com/track/minecraft" -f wav -o ./out --flat --normalize --trim-silence

# Batch file or stdin pipe with 4 concurrent workers
bad -a links.txt -f mp3_320 -j 4 --if-exists skip
cat links.txt | bad -a - -f ogg --print-path

# Machine-readable real-time NDJSON stream (for bots / external tools)
bad "https://youtu.be/jNQXAC9IVRw" -f mp3_128 -o ./cache --flat --jsonl

# Inspect track metadata without downloading (yt-dlp -J style)
bad info "https://youtu.be/jNQXAC9IVRw" --json

# Sanitize tracking params and classify URLs from stdin
echo "https://youtu.be/jNQXAC9IVRw?si=abc" | bad detect - --json

# Offline local format conversion and timestamp clipping (original untouched)
bad convert master.wav -f mp3_320 --normalize --sample-rate 48000
bad clip master.wav --start 0:15 --end 0:45 -f wav --print-path

# Shell autocompletion (bash, zsh, fish, powershell)
bad completions zsh > "${fpath[1]}/_bad"
```

### Exit Codes & Integration Contract

| Code | Meaning |
| :---: | :--- |
| `0` | All tracks/operations succeeded |
| `1` | One or more tracks failed (details emitted to `stderr` / `--jsonl` / `--json`) |
| `2` | Invalid arguments, missing input file, or no valid URLs |
| `130` | Interrupted via `Ctrl+C` (partial `.part` and temp files automatically swept) |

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
- **SIMD & resampling** — runtime-dispatched x86_64 AVX2 peak/gain loops (with clean scalar path on ARM64 / ARMv7), `rubato` synchronous FFT resampling (`44.1 / 48 kHz`), and `-54 dBFS` silence trimming with 10 ms anti-click fades.
- **Atomic file writes** — encodes to `.<name>.<id>.part` and renames on completion; stale partials are swept on startup and graceful shutdown.

---

## Architecture

```text
  GUI (Windows / macOS / Android)        Universal CLI (bad — macOS / Linux / MSI)
                │                                           │
                └─────────────────────┬─────────────────────┘
                                      ▼
                            crates/bad-core (Rust)
        ┌─────────────────────────────┴─────────────────────────────┐
        ▼                                                           ▼
  detector.rs        Sanitize params, classify platform,      storage.rs
        │            duplicate guard, oEmbed preview          Settings, 6h cache,
        ▼                                                     .m3u8 & error logs
  youtube.rs / soundcloud.rs / bandcamp.rs
        │            Resolve streams + parallel artwork fetch
        ▼
  net.rs             Memory-first fetch (<24 MiB RAM, 1 MiB Range / 6-worker HLS)
        │
        ▼
  audio.rs + dsp.rs  Symphonia / Opus ─▶ AVX2 + EBU R128 ─▶ Rubato FFT ─▶ WAV / MP3 / OGG
```

<details>
<summary><strong>Repository Workspace Layout</strong></summary>

```text
.
├── Cargo.toml                  # Rust workspace root (bad-core, bad-cli, src-tauri)
├── .github/workflows/
│   └── release.yml             # CI/CD: tests, Linux CLI, macOS DMG + Universal CLI, Windows MSI, Android APK
├── crates/
│   ├── bad-core/               # Shared GUI-free extraction, transport, DSP, encoding & storage crate
│   │   └── src/
│   │       ├── lib.rs          # Shared HTTP client, platform dispatcher, local metadata reader
│   │       ├── detector.rs     # URL parser, sanitizer, duplicate guard, oEmbed preview
│   │       ├── youtube.rs      # InnerTube client chain, visitorData cache, playlist resolver
│   │       ├── soundcloud.rs   # Dynamic client_id cache, parallel 6-worker HLS, set resolver
│   │       ├── bandcamp.rs     # data-tralbum parser, parallel album worker
│   │       ├── net.rs          # Memory-first ranged downloader with disk spill
│   │       ├── audio.rs        # Streaming decode, resample, encode, pass-through, tagging
│   │       ├── dsp.rs          # AVX2 SIMD peak/gain, ITU-R BS.1770-4 meter, TPDF dither, waveform
│   │       ├── artwork.rs      # Cover resize (max 1000x1000 JPEG) & ambient RGB extraction
│   │       ├── storage.rs      # Settings, history, 6h session cache, .m3u8 writer, error logs
│   │       └── models.rs       # Shared serde domain types
│   └── bad-cli/                # Standalone universal `bad` CLI binary (clap + NDJSON/JSON + completions)
│       └── src/main.rs
├── src-tauri/                  # Tauri v2 desktop & Android shell
│   ├── src/
│   │   ├── lib.rs              # Tauri IPC, bad-audio:// HTTP 206 Range protocol, tray, tests
│   │   ├── platform.rs         # Windows (Acrylic/DWM/CF_HDROP), macOS (Vibrancy), Android stubs
│   │   └── downloader.rs       # Decoupled network (1-4) & adaptive CPU encoder (2-4) pools
│   ├── android-patch/          # Kotlin MediaStore.Downloads & FileProvider Share bridge
│   ├── redist/                 # Windows uninstaller (+ MSVC CRT DLLs & bad.exe during MSI packaging)
│   └── icons/                  # Multi-size .ico, .icns, and PNG icons
└── ui/
    ├── index.html              # Responsive desktop & mobile shell, player dock, clip studio
    ├── styles.css              # Clear/Balanced/Solid glass tokens, elastic transitions
    ├── app.js                  # Queue reconciliation, HiDPI canvas waveform, SMTC, mobile bridge
    ├── fonts/                  # Bundled variable fonts (Plus Jakarta Sans, Inter, Geist, JetBrains Mono)
    └── icons/                  # Official Phosphor Icons & Simple Icons SVG sprite
```

</details>

---

## Installation

Grab the latest binaries from **[Releases](https://github.com/z3r0-team/BinAD/releases/latest)**:

### Windows 10 / 11 (x64)
1. Run `BaD_<version>_x64_en-US.msi`. WebView2 Bootstrapper, MSVC runtime DLLs, and `bad.exe` CLI (`C:\Program Files\BaD\bad.exe`) are bundled inside the installer.
2. To uninstall while keeping `Documents\BaD` intact, use **Settings → Apps** or run `Uninstall BaD.cmd`.

### macOS 11+ (Desktop App & Universal CLI)
- **Desktop App:** Open `BaD_<version>_aarch64.dmg` (Apple Silicon) or `BaD_<version>_x64.dmg` (Intel) and drag **BaD.app** to **Applications**. If Gatekeeper warns on first launch, run once:
  ```bash
  xattr -cr /Applications/BaD.app
  ```
- **Universal CLI (`arm64` + `x86_64`):**
  ```bash
  tar -xzf bad-<version>-macos-universal.tar.gz
  sudo install -m 755 bad /usr/local/bin/bad
  bad --version
  ```

### Linux (Standalone `bad` CLI)
Download `bad-<version>-linux-x86_64.tar.gz` (statically linked musl) or `bad-<version>-linux-aarch64.tar.gz`:
```bash
tar -xzf bad-<version>-linux-x86_64.tar.gz
sudo install -m 755 bad /usr/local/bin/bad
bad --version
```

### Android 7+ (Universal APK — `arm64-v8a` & `armeabi-v7a`)
1. Download `BaD_<version>_universal.apk` and tap to install (enable **Install unknown apps** if prompted).
2. Downloaded tracks export automatically to **`Download/BaD/downloaded/<platform>/`** (and error logs to **`Download/BaD/not_downloaded/<platform>/`**) via Android `MediaStore`—no invasive storage permissions required on Android 10–15.

### Default Output & Config Paths

| Data | Windows | macOS / Linux | Android |
| :--- | :--- | :--- | :--- |
| **Settings & Cache** | `%APPDATA%\com.binnn.bad\` | `~/Library/Application Support/com.binnn.bad/` (`~/.config/com.binnn.bad/`) | App internal storage |
| **Downloads** | `Documents\BaD\downloaded\<platform>\` | `~/Documents/BaD/downloaded/<platform>/` | `Download/BaD/downloaded/<platform>/` |
| **Error Logs** | `Documents\BaD\not_downloaded\<platform>\` | `~/Documents/BaD/not_downloaded/<platform>/` | `Download/BaD/not_downloaded/<platform>/` |

You can optionally drop a custom `clients.json` into the config directory to override YouTube InnerTube client profiles without rebuilding.

---

## Build from Source

### Prerequisites
- **Rust** stable toolchain (`rustup` / `cargo`)
- **Tauri CLI v2** (`npm install -g @tauri-apps/cli@2`) — required only for desktop/Android GUI bundles
- **Windows:** Visual Studio 2022 C++ Build Tools + Windows SDK
- **macOS:** Xcode Command Line Tools (`xcode-select --install`)

### Commands

```bash
# Run all workspace unit tests (SIMD, EBU R128 LUFS, TPDF dither, detector, CLI parsers, serde)
cargo test --workspace

# Build standalone `bad` CLI binary only
cargo build --release -p bad-cli

# Build native desktop installer (MSI on Windows, DMG on macOS)
tauri build --bundles msi   # Windows
tauri build --bundles dmg   # macOS
```

---

## Credits & Attribution

- **Author:** Developed with love by **BINNN**
- **Bug Reports:** Discord `@biinyourbae`
- **Support:** https://sociabuzz.com/biinyourbae/tribe

### Upstream Acknowledgments
- **[yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp)** — original extractor source and protocol reference ported into this project.
- **[erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything)** — Rust porting workflow used to convert and structure the Rust codebase.
- **Core open-source crates & assets:** `tauri`, `clap`, `window-vibrancy`, `symphonia`, `rubato`, `opus-decoder`, `mp3lame-encoder`, `vorbis-enc`, `hound`, `id3`, `Phosphor Icons`, `Simple Icons`.

---

## License

Released under the [MIT License](LICENSE).
