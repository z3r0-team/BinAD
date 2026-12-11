# B(IN)ATCH AUDIO DOWNLOADER (`BinAD`)

Desktop audio downloader built in Rust + Tauri v2 for **YouTube**, **SoundCloud**, and **Bandcamp**. Zero runtime dependency on `yt-dlp`, `ffmpeg`, Python, or Node.js.

## Features

- **Multi-platform batch queue** — paste one or many links (or drop a `.txt` / `.csv` / `.m3u` file); YouTube, SoundCloud, and Bandcamp URLs are detected automatically.
- **Output formats** — `WAV` (16-bit PCM with TPDF dither + RIFF `LIST/INFO`), `MP3 128k` (with direct pass-through when source is already 128k MP3), `MP3 320k` (LAME + ID3v2.3 + cover art), and `OGG` (Vorbis VBR + `METADATA_BLOCK_PICTURE`).
- **Audio processing** — optional ITU-R BS.1770-4 / EBU R128 loudness normalization (`-14.0 LUFS`, `-1.0 dBTP` ceiling), leading/trailing silence trim, and FFT resampling (`Original`, `44.1 kHz`, `48 kHz`) via `rubato`.
- **Built-in player & clip studio** — floating player dock with 96-bar HiDPI canvas waveform, hover time scrubbing, interactive Start/End clip export, local format re-convert, Windows SMTC media controls, and album/playlist tracklist drawer (`.m3u8` generated automatically).
- **Windows desktop integration** — native Acrylic frosted glass (`Clear` / `Balanced` / `Solid`), `Auto` / `Light` / `Dark` theme sync, taskbar progress, system tray minimize, and `CF_HDROP` audio file copy (`Ctrl+V` into Discord, Explorer, or DAWs).
- **Structured output & logs**
  - Completed files: `Documents\B(IN)ATCH AUDIO DOWNLOADER\downloaded\<youtube|soundcloud|bandcamp>\`
  - Error logs: `Documents\B(IN)ATCH AUDIO DOWNLOADER\not_downloaded\<youtube|soundcloud|bandcamp>\`

## Installation (Windows 10 / 11 x64)

Download `B(IN)ATCH AUDIO DOWNLOADER_2.1.0_x64_en-US.msi` from the [Releases](https://github.com/z3r0-team/BinAD/releases) page and run it. WebView2 Evergreen Bootstrapper and MSVC runtime DLLs are bundled in the installer.

To uninstall, use Windows **Settings → Apps** or run `Uninstall B(IN)ATCH AUDIO DOWNLOADER.cmd` (downloaded audio files in `Documents` are preserved).

## Building from Source

### Prerequisites

- Rust toolchain (`rustup` / `cargo`, `x86_64-pc-windows-msvc`)
- Visual Studio C++ Build Tools + Windows SDK
- Tauri CLI v2 (`cargo install tauri-cli --version "^2"`)

### Commands

```powershell
# Run unit tests
cd src-tauri
cargo test --lib

# Build Windows MSI installer
cd ..
cargo tauri build --bundles msi
```

> To bundle MSVC runtime DLLs inside a standalone MSI for machines without the Visual C++ Redistributable, copy `vcruntime140.dll`, `vcruntime140_1.dll`, and `msvcp140.dll` into `src-tauri/redist/` before running `cargo tauri build`.

## Credits & Support

- Developed with love by **BINNN**
- Bug reports: Discord `@biinyourbae`
- Support / Appreciate: https://sociabuzz.com/biinyourbae/tribe

## License

[MIT](LICENSE)
