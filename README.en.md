[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> This is a translation of the Korean README.

# startrail-bms-viewer-rs

A viewer for **Sixtar Gate: STARTRAIL** that extracts BMS, cover art (16:9) and audio.
It is a port of `startrail-bms-viewer` (built with C#/.NET 10 + Avalonia) to **Tauri v2 + Rust + React**.

## Features
- Finds `SXGTBIN_*` charts and `<songId>_jacket` cover art (16:9) in `StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle`. The `adventure_*`, `localization*` and `common*` bundles are skipped.
- Decrypts the encrypted charts by reversing `Lyrebird.Encrypter`, restoring the original `Mikazuki (#MKV::10000)` text.
- Extracts FSB5 audio from `StreamingAssets\<songId>.bank` (FMOD) and converts it with FFmpeg.
- Converts charts back to `.bms` in the `#BMSEDITER_PROFILE startrail` format.
- Supports song search and filters (`전체` (All) / `차트 있음` (Has chart) / `음원(.bank) 있음` (Has audio (.bank)) / `커버 있음` (Has cover)), per-difficulty BMS preview, copy and save, and viewing the decrypted `#MKV` text.
- Extracts all checked songs at once. You can choose the audio format (`ogg` / `mp3` / `wav` / `flac`) and what to include: `커버 PNG(16:9)` (cover PNG, 16:9), `전 난이도 BMS` (BMS for all difficulties), `info.json`, `음원 태그·커버 임베딩` (audio tags and embedded cover art), and `한 폴더에 평탄 저장` (save flat into one folder).
- A single bundle can be as large as about 98 MB, so the scanner reads only the header and the SerializedFile sections to cut scan time.

## BMS Conversion Format
- `#BMSEDITER_PROFILE startrail`
- Channels: `11`, `12`, `13`, `14`, `15`, `18`
- Notes: normal hold `02` / `03`, gate `04` / `05` (`GateMarker` is excluded)
- Notes are placed at 192 ticks per measure, then reduced by the greatest common divisor.

## Tech Stack
- Tauri 2 (`tauri-plugin-dialog`)
- Rust: `rayon`, `lz4_flex`, `lzma-rs`, `texture2ddecoder`, `png`, `lofty`
- React 19 + TypeScript + Vite

UnityFS bundles (LZ4/LZMA), SerializedFile and TypeTree are read directly in Rust code, with no external tools.

## Requirements
- Windows
- Node.js and npm
- Rust toolchain (`cargo`) and a Tauri v2 build environment
- FFmpeg: used for audio conversion. The app looks for `C:\ffmpeg\bin\ffmpeg.exe` or an `ffmpeg.exe` on `PATH`.
- Game installation folder: the app checks the default paths first; if it finds none, pick the folder in the app.

## Build & Run
```powershell
npm install
npx tauri dev                 # Run in development mode
npx tauri build --no-bundle   # Build a single Release executable
```
The executable is created at `src-tauri\target\release\startrail-bms-viewer-rs.exe`.

## Tests
```powershell
cd src-tauri
cargo test --release -- --nocapture
```
If the game folder is not found, the tests against the real game folder are skipped.
