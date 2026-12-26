[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

# startrail-bms-viewer-rs

**Sixtar Gate: STARTRAIL** 전용 BMS · 커버(16:9) · 음원 추출 뷰어입니다.
C#/.NET 10 + Avalonia로 만든 `startrail-bms-viewer`를 **Tauri v2 + Rust + React**로 옮긴 버전입니다.

## 주요 기능
- 곡 목록: 게임 화면처럼 맨 왼쪽에 자켓이 보이고 곡 제목·아티스트·난이도로 보여 주며, 제목·아티스트·ID로 검색됩니다.
- `StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle`에서 `SXGTBIN_*` 차트와 `<곡ID>_jacket` 커버(16:9)를 찾습니다. `adventure_*`, `localization*`, `common*` 번들은 건너뜁니다.
- 암호화된 차트를 `Lyrebird.Encrypter`의 역순으로 풀어 `Mikazuki (#MKV::10000)` 원문으로 되돌립니다.
- `StreamingAssets\<곡ID>.bank`(FMOD)에서 FSB5 음원을 꺼내 FFmpeg로 변환합니다.
- 차트를 `#BMSEDITER_PROFILE startrail` 규격의 `.bms`로 되돌립니다.
- 곡 검색·필터(`전체` / `차트 있음` / `음원(.bank) 있음` / `커버 있음`), 난이도별 BMS 미리보기·복사·저장, 복호화한 `#MKV` 원문 보기를 지원합니다.
- 체크한 곡을 한 번에 추출합니다. 음원 형식(`ogg` / `mp3` / `wav` / `flac`)과 포함 항목(커버 PNG(16:9), 전 난이도 BMS, `info.json`, 음원 태그·커버 임베딩, 한 폴더에 평탄 저장)을 고를 수 있습니다.
- 번들 하나가 최대 약 98 MB로 커서, 헤더와 SerializedFile 구간만 부분적으로 읽어 스캔 시간을 줄였습니다.

## BMS 변환 규격
- `#BMSEDITER_PROFILE startrail`
- 채널: `16` LL, `11` L, `12` R, `13` RR, `14` LT, `15` RT, `18` GATE (sxtg2 모드가 읽는 레인과 같음)
- 노트: 일반 `01`, 홀드 `02` / `03`, 게이트 열림/닫힘 `04` / `05` (`GateMarker`; 건반 노트와 겹치지 않는 채널에 놓음). 마디선·연출 마커는 제외
- 마디당 768틱으로 배치한 뒤 최대공약수로 줄입니다.

## BMS 출력 규칙
- **오프셋:** Mikazuki `#TPO::VAL`(ms)을 마디 0이 시작하는 음원 시각으로 봅니다(파서 시간 모델과 동일). 이 시각을 `T0`초라 하면 `#BMSEDITER_PROFILE` 바로 아래에 `#BMSEDITER_OFFSET <-T0×1000>`(ms, 최대 소수 4자리, 0이면 생략)을 씁니다. 에디터 기준으로 차트 시간 = 음원 시간 + ms/1000이므로 모든 노트에서 차트 시간 − 음원 시간이 같은 값이 됩니다. 마디 0보다 앞선 노트가 있으면 정수 마디만큼 리드인을 붙이고 오프셋에 반영합니다.
- **겹침 처리:** 같은 채널·같은 칸에 이벤트가 겹쳐도 덮어쓰지 않습니다. 겹치면(동시 노트, 홀드 끝 = 다음 홀드 시작) 홀드 끝 마커는 제자리에 두고 다른 이벤트를 1/768 마디 옆 빈 칸으로 옮깁니다. 그래도 자리가 없을 때만 합치고 개수를 경고로 알립니다.
- **BPM 테이블:** 1e-6 단위로 같은 값을 묶어 `#BPM01`..`#BPMFF`(255개)까지 씁니다. 넘치는 변경은 출력하지 못한 개수를 경고로 알립니다.
- **경고·오류 표시:** 변환 경고는 BMS 탭의 노란 상자와 추출 로그에, 읽지 못한 차트는 빨간 상자와 상태 표시줄에 사유와 함께 나타납니다.
- **파일 이름:** 금지 문자(`<>:"/\|?*`)와 제어 문자는 `_`로 바꾸고, 120자로 자른 뒤 끝의 공백·마침표를 지웁니다. `CON`·`PRN`·`AUX`·`NUL`·`COM1`–`COM9`·`LPT1`–`LPT9`(대소문자·확장자 무관)에는 `_`를 붙이고, 한 번의 추출 안에서 겹치는 이름에는 번호를 붙입니다.
- **입력 안전 가드:** `#TITLE`·차트명의 개행·제어 문자는 공백으로 바꿔 헤더 인젝션을 막고, Lyrebird/Mikazuki의 선행 UTF-8 BOM, 비유한(`NaN`/`Infinity`) BPM·오프셋·박자, 중복 `LNK:1` 홀드 시작점 유실을 방지합니다. 번들 `info_at_end` 헤더 중첩과 대용량 텍스처 OOM 할당을 거부하며, `.bms` 단건 저장도 Windows 예약 장치명과 금지 문자를 정제합니다. 음원·커버·BMS·`info.json` 저장은 동일 디렉터리 임시 파일을 통한 원자적 교체를 사용하고, FFmpeg 변환에는 120초 타임아웃을 적용합니다. 곡 상세 조회·일괄 추출은 같은 번들의 커버와 차트를 한 번만 열어 처리하고, WAV 단독 추출 시 불필요한 커버 번들 로드를 건너뜁니다.

## 알려진 한계
- `#TPO::VAL`의 부호와 기준점은 파서 모델(음원 시작 기준, 양수 = 늦게 시작)을 따릅니다. 실제 게임 음원과 맞춰 본 싱크 검증은 아직 없습니다.
- 1/768 마디 옆으로 옮긴 이벤트는 원래 위치와 최대 약 1/768 마디(120 BPM에서 약 2.6 ms) 차이가 납니다. 같은 레인의 동시 노트는 이렇게 약간 어긋난 두 노트가 됩니다.
- BPM 종류가 255개를 넘으면 초과분 변경은 출력되지 않고 경고만 표시됩니다.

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
