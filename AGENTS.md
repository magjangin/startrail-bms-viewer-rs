# startrail-bms-viewer-rs (`AGENTS.md`)

**Sixtar Gate: STARTRAIL** 전용 BMS · 커버(16:9) · 음원(`.bank` FSB5) 추출 뷰어 (**Tauri v2 + Rust + React 19**).
기존 C#/.NET 10 + Avalonia 프로젝트(`H:\source\repos\startrail-bms-viewer`)를 경량 네이티브 Rust 백엔드와 React 다크 모드 UI로 완전 이식한 버전이다.

## 대상 게임 및 스캔 경로
- **기본 게임 경로:** `H:\steam\steamapps\common\Sixtar Gate STARTRAIL` (Steam App ID `1802720`, Build `26945073`, LastUpdated `2026-11-27`, `AutoUpdateBehavior=0` 미고정)
- **차트·커버 번들:** `Sixtar Gate STARTRAIL_Data\StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle`
  - `adventure_*`, `localization*`, `common*` 접두사 번들은 자동 제외
  - 번들 내 `TextAsset` 중 `SXGTBIN_*`을 차트 슬롯으로 인덱싱, `Texture2D` 중 `<곡ID>_jacket` (16:9 직사각형)을 커버로 매핑
- **음원 파일:** `Sixtar Gate STARTRAIL_Data\StreamingAssets\<곡ID>.bank`
  - FMOD `.bank` 바이너리 내부 `FSB5` 시그니처 오프셋을 탐색해 원시 FSB5 청크를 추출하고 FFmpeg(`ogg`/`mp3`/`wav`/`flac`) + `lofty` 태그/커버 임베딩으로 변환

## 아키텍처 및 핵심 모듈
- **Rust 백엔드 (`src-tauri/src/`):**
  - `unity_bundle.rs`: 순수 Rust UnityFS(LZ4/LZMA) + `SerializedFile` TypeTree 파서.
    - **성능 최적화 (Seek+Read 스트리밍):** STARTRAIL 번들은 1곡당 최대 ~98 MB(전체 277개 약 9.5 GB, 대용량 `.resS` BGA 포함)이므로 `open_assets_only()`가 파일 전체를 읽지 않고 헤더·블록 테이블·SerializedFile 구간만 `File::seek` + `read_exact`로 부분 읽기 수행 → 277개 병렬(`rayon`) 스캔 시간이 83.3초 → **7.75초**(워밍 캐시 기준)로 약 10.7배 단축.
    - **안전 가드:** LZMA 5바이트 props·단일 블록 512 MiB 상한·사전 예약 상한, `format_ver >= 7` 정렬 절단 및 `checked_add`/`try_from` 오프셋 오버플로 가드, `info_at_end` 블록 경계(`data_end = info_pos`) 및 헤더 중첩(`info_pos < header_end`) 거부, `read_count_i32/u32`, `read_object_name` 음수 길이 거부, TypeTree 재귀 깊이(64) 및 크기 0 `Array` 루프 가드, 빈 `source_path`의 `.resS` 오매칭 방지.
  - `lyrebird.rs`: `Lyrebird.Encrypter` 역연산 (UTF-8 BOM 제거 → `\r`/`\n` 제거 → `BoxInvert(8)` → `Trim('F')` → `DecodeAscii('X')` → 문자열 역순).
  - `mikazuki_parser.rs`: `#MKV::10000` 포맷(`#TPO::VAL`, `#LNE`, `#ARB` BPM/LEN, `#NOT` VAL/LNK 1·2 홀드 매칭, GATE 노트 판별) 파서. UTF-8 BOM 제거, `NaN`/`Infinity` 수치 가드, 중복 `LNK:1` 홀드 시작점의 탭/게이트 보존.
  - `bms_exporter.rs`: `#BMSEDITER_PROFILE startrail` 규격 `.bms` 역변환기 (`16` LL, `11` L, `12` R, `13` RR, `14` LT, `15` RT, `18` GATE 채널, 홀드 `02`/`03`, 게이트 개폐(`GateMarker`) `04`/`05`, 192틱 GCD 축약, 칸 충돌 시 384/768 세분화·1/768 이웃 칸 배치로 끝 마커 보존, `#TPO` 기반 `#BMSEDITER_OFFSET`, `#TITLE` 개행·제어문자 제거로 헤더 인젝션 방지, 비유한/0 이하 BPM·beat 가드 및 마디 번호 음수 래핑 방지).
  - `bundle_scanner.rs`: `rayon` 병렬 번들 인덱싱(UTF-8 문자 경계 안전 접두 검사, 정확 일치 `<곡ID>_jacket` 덮어쓰기 방지, 번들/SerializedFile 파싱 오류 `stderr` 로깅) 및 번들당 1회 오픈으로 전 난이도를 로드하는 `load_charts_for_song`.
  - `media_exporter.rs`: `texture2ddecoder` + `png` 상하 반전 PNG 디코딩(16,384 px 차원 상한, 블록 압축 최소 크기 검사, `try_reserve_exact` OOM 방지 할당, 버퍼 무복사 슬라이스 디코딩, `extract_cover_png_from_sf`로 커버+차트 번들 공유), `.bank` FSB5 추출(`fsb_idx == 0` 무복사·오프셋 시 `drain`), FFmpeg 변환(중복·비허용 포맷 정규화, `OsString` 경로 결합, `lofty` 태그 오류 경고 수집), WAV 단독 추출 시 불필요한 커버/번들 오픈 생략, `flat_layout` 병렬 디렉터리 삭제 경합 방지, `info.json` 단독 추출 지원, 파일 쓰기 오류 경고 수집.
  - `lib.rs`: Tauri v2 IPC 커맨드 (`get_default_paths`, `load_library`, `load_song_detail`, `export_songs`, `save_text_file`, `open_folder`) 및 단위·실측 테스트. `Mutex` 포이즈닝 복구, `open_folder` 디렉터리 검사, `save_text_file` 빈 경로 가드, `export_songs` 빈 출력 경로·중복 ID 제거 가드, `load_song_detail` 단일 번들/`SerializedFile` 공유.
- **React 프론트엔드 (`src/`):**
  - `App.tsx`, `types.ts`, `styles.css`: 다크 모드 2-패널 UI (게임 폴더 선택/스캔·Enter 실행, 검색·필터, 체크박스 일괄 추출, 16:9 자켓 프리뷰, 난이도별 BMS 뷰어·복사·저장, 복호화 `#MKV` 원문 탭, 추출 설정 및 결과 로그). `useRef` 스캔 요청 번호·`StrictMode` 취소 가드로 레이스 방지, 곡 전환 시 이전 `detail` 즉시 초기화, 파일 다이얼로그 오류 처리, `.bms` 단건 저장 시 Windows 예약 장치명·금지 문자·끝 공백/마침표 정제(`sanitizeSaveFileName`), 난이도 탭 인덱스 복합 키.
- **Tauri 설정:** Vite dev port `1428`, identifier `com.hwayoungwang.startrail-bms-viewer-rs`, productName `STARTRAIL BMS Viewer RS`.

## 실측 검증 결과 (`cargo test --release -- --nocapture`)
- **컴파일 경고:** 0개
- **테스트:** 17 / 17 통과 (단위 테스트 16개 + 실제 게임 폴더 실측 1개: `test_real_startrail_game_folder_scan_and_decode`)
  - `unity_bundle`: LZMA 왕복, 손상 크기/헤더 정렬 절단 거부, TypeTree 깊이·크기 0 배열·빈 리소스 경로 가드
  - `lyrebird`: 암호문/평문 판별, 왕복, UTF-8 BOM 및 선행 공백 처리
  - `mikazuki_parser`: BOM·비유한 수치·중복 `LNK:1` 보존
  - `bms_exporter`: 오프셋, 연쇄 홀드/게이트, 0 오프셋, 정확 해상도 선택, `#TITLE` 인젝션 및 비유한 값 가드
  - `bundle_scanner`: 멀티바이트 UTF-8 난이도 라벨
  - `media_exporter`: 예약 장치명/금지 문자 파일명 정제, FSB5 무복사/`drain`, 텍스처 가드, 포맷 정규화
- **실제 게임 폴더 실측 (`H:\steam\steamapps\common\Sixtar Gate STARTRAIL`):**
  - 번들 277개 스캔 → **총 277곡, 차트 2,247개**, 커버 275곡, 음원(`.bank`) 262곡 — 기존 **7,752 ms**, 2026-12-20 재측정 콜드 **60,185 ms** / 워밍 **841 ms**
  - 샘플 `'3yearcat' / 'SXGTBIN_02'`: BPM 175, 노트 126 (탭 112, 홀드 5, 게이트 9), BMS **1,604 바이트**, 커버 PNG 2,909,661 바이트, 오디오 FSB5 7,540,416 바이트 — 기존 **161 ms**, 2026-12-20 워밍 **178 ms** (콜드 **1,567 ms**)

## 빌드 및 패키징 명령
```powershell
# 프론트엔드 의존성 설치 및 빌드 (TypeScript 타입 검사 포함)
Set-Location "H:\source\repos\startrail-bms-viewer-rs"
npm install
npm run build

# Rust 릴리스 테스트 (실제 게임 폴더 실측 포함) 및 정적 점검
Set-Location "H:\source\repos\startrail-bms-viewer-rs\src-tauri"
cargo test --release -- --nocapture
cargo clippy --all-targets

# Release 단일 .exe 패키징
Set-Location "H:\source\repos\startrail-bms-viewer-rs"
npx tauri build --no-bundle
```
- **패키징 결과물:** `H:\source\repos\startrail-bms-viewer-rs\src-tauri\target\release\startrail-bms-viewer-rs.exe` (**11.40 MB** / `11,949,568 bytes`)

## 레인 배정의 근거 (2026-12-22)

- 게임 `RhythmGame.LaneIndex`는 `LL=0, L=1, R=2, RR=3, LT=4, RT=5, GATE=6, OPEN=9`, sxtg2 `BmsParser.LaneMapping`은 `16→0, 11→1, 12→2, 13→3, 14→4, 15→5, 18→6`이다. 그래서 `16=LL, 11=L, 12=R, 13=RR, 14=LT, 15=RT, 18=GATE`. 같은 표가 STARTRAIL 모드 레포 `docs/02-systems/BMS_CONVERSION.md`에 기계어로 확인되어 있다.
- 채보의 레인은 `Lane_LL/L/R/RR/LT/RT`, `Lane_GATE`(또는 `Lane_Gate`), `GateMarker`(TAG `Gate Open`, 시작·끝 쌍), `Lane_BAR_LINE`(마디선), `Lane_EFFECT`·`Lane_EFFECT2`(연출)뿐이다(2247개 채보 전수 확인).
- `Lane_GATE`는 가운데 건반이라 `01`/`02`/`03`, `GateMarker`가 게이트 개폐라 `04`/`05`다. 둘을 "GATE가 들어간 이름"으로 묶지 않는다.
- **실패했던 방법:** 이름을 부분 일치(`Contains("_L")` 등)로 찾던 예전 코드는 마디선 약 5만 2천 개를 노트로, 가운데 건반 노트 약 18만 개를 게이트 열림으로 내보냈고, `L`과 `LT`가 한 채널에 겹쳤으며, 진짜 게이트 개폐는 빠졌다. 레인 이름은 `startrail_lane.rs`에서 통째로 비교하고, 모르는 이름은 짐작하지 않고 경고로 알린다.
- 게이트 `04`/`05`는 모드가 채널을 가리지 않으므로 그 순간 건반 노트가 없는 채널에 놓는다. 앞 게이트가 닫히는 순간 다음이 열리면 같은 채널에 두어 닫힘 → 열림 순서를 지킨다.
- 이 날짜보다 먼저 뽑은 `.bms`는 레인이 틀리므로 다시 뽑아야 한다.
- **전곡 비교(2026-12-22):** 닷넷판과 Rust판으로 게임의 모든 채보를 뽑아 노트 단위로 비교했다. 2247개 채보에서 레인별 노트 수가 원본과 모두 같다.

## 구간(#ARB)과 노트 시각 규칙 (2026-12-22 확인)

게임 기계어(`SixtarGate.MikazukiConverter.Parse`, `Sixtarithm.Pattern.GetBlockIndexByWeight`·`GetGlobalTimingByWeight`)로 확인했다.

- 노트의 전체 위치 = 구간 시작 위치(앞 구간 `LEN`의 합) + `VAL`. 시각은 노트가 **적힌 구간이 아니라** 그 전체 위치가 놓이는 구간의 BPM으로 계산한다. 노트를 전부 첫 구간에 몰아 적은 채보가 10개 있다(succubus 15_L 등).
- 위치 w가 놓이는 구간은 누적 끝 위치가 w보다 큰 첫 구간이다. `LEN:[0,1]` 구간은 시간이 흐르지 않는다(곡 끝에 붙은 채보가 704개, 4박으로 세면 안 된다).
- `sense` `SXGTBIN_17_L`과 `alicein` `SXGTBIN_16`은 `LEN`이 0과 음수로 깨져 있어 게임 규칙대로 해도 음악과 맞지 않는다. 같은 곡 다른 난이도의 `#ARB`를 빌리면 노트가 100% 겹치므로 그렇게 읽는다(`mikazuki_parser::borrow_tempo`). **이 두 곡은 다시 뽑아야 한다.** 다른 채보는 곡 끝의 쓸모없는 BPM 줄만 사라지고 노트는 그대로다.
- STARGAZER 채보 168개에는 이런 경우가 없어 STARGAZER 뷰어는 고치지 않았다.
- .NET판 `startrail-bms-viewer`와 전 채보 출력이 같아야 한다(2,247개 중 2,245개 동일, 나머지 둘은 칸 반올림 2ms 이내).
