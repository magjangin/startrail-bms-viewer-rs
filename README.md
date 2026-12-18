[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

# startrail-bms-viewer-rs

**Sixtar Gate: STARTRAIL** 전용 BMS · 커버(16:9) · 음원 추출 뷰어입니다.
C#/.NET 10 + Avalonia로 만든 `startrail-bms-viewer`를 **Tauri v2 + Rust + React**로 옮긴 버전입니다.

## 주요 기능
- `StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle`에서 `SXGTBIN_*` 차트와 `<곡ID>_jacket` 커버(16:9)를 찾습니다. `adventure_*`, `localization*`, `common*` 번들은 건너뜁니다.
- 암호화된 차트를 `Lyrebird.Encrypter`의 역순으로 풀어 `Mikazuki (#MKV::10000)` 원문으로 되돌립니다.
- `StreamingAssets\<곡ID>.bank`(FMOD)에서 FSB5 음원을 꺼내 FFmpeg로 변환합니다.
- 차트를 `#BMSEDITER_PROFILE startrail` 규격의 `.bms`로 되돌립니다.
- 곡 검색·필터(`전체` / `차트 있음` / `음원(.bank) 있음` / `커버 있음`), 난이도별 BMS 미리보기·복사·저장, 복호화한 `#MKV` 원문 보기를 지원합니다.
- 체크한 곡을 한 번에 추출합니다. 음원 형식(`ogg` / `mp3` / `wav` / `flac`)과 포함 항목(커버 PNG(16:9), 전 난이도 BMS, `info.json`, 음원 태그·커버 임베딩, 한 폴더에 평탄 저장)을 고를 수 있습니다.
- 번들 하나가 최대 약 98 MB로 커서, 헤더와 SerializedFile 구간만 부분적으로 읽어 스캔 시간을 줄였습니다.

## BMS 변환 규격
- `#BMSEDITER_PROFILE startrail`
- 채널: `11`, `12`, `13`, `14`, `15`, `18`
- 노트: 일반 홀드 `02` / `03`, 게이트 `04` / `05` (`GateMarker`는 제외)
- 마디당 192틱으로 배치한 뒤 최대공약수로 줄입니다.

## 기술 스택
- Tauri 2 (`tauri-plugin-dialog`)
- Rust: `rayon`, `lz4_flex`, `lzma-rs`, `texture2ddecoder`, `png`, `lofty`
- React 19 + TypeScript + Vite

UnityFS 번들(LZ4/LZMA), SerializedFile, TypeTree는 외부 도구 없이 Rust 코드로 직접 읽습니다.

## 준비물
- Windows
- Node.js와 npm
- Rust 툴체인(`cargo`)과 Tauri v2 빌드 환경
- FFmpeg: 음원 변환에 씁니다. `C:\ffmpeg\bin\ffmpeg.exe` 또는 `PATH`에 있는 `ffmpeg.exe`를 찾습니다.
- 게임 설치 폴더: 앱이 기본 경로를 먼저 찾아보고, 없으면 앱에서 직접 고르면 됩니다.

## 빌드 및 실행
```powershell
npm install
npx tauri dev                 # 개발 모드로 실행
npx tauri build --no-bundle   # Release 단일 실행 파일 만들기
```
실행 파일은 `src-tauri\target\release\startrail-bms-viewer-rs.exe`에 만들어집니다.

## 테스트
```powershell
cd src-tauri
cargo test --release -- --nocapture
```
게임 폴더를 찾지 못하면 실제 게임 폴더 테스트는 건너뜁니다.
