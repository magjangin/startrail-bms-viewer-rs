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
  - `bms_exporter.rs`: `#BMSEDITER_PROFILE startrail` 규격 `.bms` 역변환기 (`16` LL, `11` L, `12` R, `13` RR, `14` LT, `15` RT, `18` GATE 채널, 홀드 `02`/`03`, 게이트 개폐(`GateMarker`) `04`/`05`, 768틱 GCD 축약, 칸 충돌 시 1/768 이웃 칸 배치로 끝 마커 보존, `#TPO` 기반 `#BMSEDITER_OFFSET`, `#TITLE` 개행·제어문자 제거로 헤더 인젝션 방지, 비유한/0 이하/극소(`bpm_key <= 0`) BPM·beat 가드 및 마디 번호 음수 래핑 방지).
  - `bundle_scanner.rs`: `rayon` 병렬 번들 인덱싱(UTF-8 문자 경계 안전 접두 검사, 정확 일치 `<곡ID>_jacket` 덮어쓰기 방지, 번들/SerializedFile 파싱 오류 `stderr` 로깅) 및 번들당 1회 오픈으로 전 난이도를 로드하는 `load_charts_for_song`.
  - `media_exporter.rs`: `texture2ddecoder` + `png` 상하 반전 PNG 디코딩(16,384 px 차원 상한, 블록 압축 최소 크기 검사, `RGBA32` 포함 `try_reserve_exact` OOM 방지 할당, 버퍼 무복사 슬라이스 디코딩, `extract_cover_png_from_sf`로 커버+차트 번들 공유), `.bank` FSB5 추출(`fsb_idx == 0` 무복사·오프셋 시 `drain`), FFmpeg 변환(중복·비허용 포맷 정규화, `OsString` 경로 결합, 120초 제한(`ffmpeg_runner.rs`)·`stderr` 스레드 수집·초과 시 강제 종료 및 회수, `lofty` 태그 오류 경고 수집), 동일 디렉터리 임시 파일 원자적 교체(`write_file_atomic`: 음원·커버·BMS·`info.json`), WAV 단독 추출 시 불필요한 커버/번들 오픈 생략, `flat_layout` 병렬 디렉터리 삭제 경합 방지, `info.json` 단독 추출 지원, 파일 쓰기 오류 경고 수집.
  - `lib.rs`: Tauri v2 IPC 커맨드 (`get_default_paths`, `load_library`, `load_song_detail`, `export_songs`, `save_text_file`, `open_folder`) 및 단위·실측 테스트. `Mutex` 포이즈닝 복구, `open_folder` 디렉터리 검사, `save_text_file` 빈 경로 가드 및 `write_file_atomic` 원자적 저장, `export_songs` 빈 출력 경로·중복 ID 제거 가드, `load_song_detail` 단일 번들/`SerializedFile` 공유.
- **React 프론트엔드 (`src/`):**
  - `App.tsx`, `types.ts`, `styles.css`: 다크 모드 2-패널 UI (게임 폴더 선택/스캔·Enter 실행, 검색·필터, 체크박스 일괄 추출, 16:9 자켓 프리뷰, 난이도별 BMS 뷰어·복사·저장, 복호화 `#MKV` 원문 탭, 추출 설정 및 결과 로그). `useRef` 스캔 요청 번호·`StrictMode` 취소 가드로 레이스 방지, 곡 전환 시 이전 `detail` 즉시 초기화, 파일 다이얼로그 오류 처리, `.bms` 단건 저장 시 Windows 예약 장치명·금지 문자·끝 공백/마침표 정제(`sanitizeSaveFileName`), 난이도 탭 인덱스 복합 키.
- **Tauri 설정:** Vite dev port `1428`, identifier `com.hwayoungwang.startrail-bms-viewer-rs`, productName `STARTRAIL BMS Viewer RS`.

## 실측 검증 결과 (`cargo test --release -- --nocapture`)
- **컴파일 경고:** 0개
- **테스트:** 48 / 48 통과 (단위 테스트 + 실제 게임 폴더 실측 2개: `test_real_startrail_game_folder_scan_and_decode`, 자켓·제목)
  - `unity_bundle`: LZMA 왕복, 손상 크기/헤더 정렬 절단 거부, TypeTree 깊이·크기 0 배열·빈 리소스 경로 가드
  - `lyrebird`: 암호문/평문 판별, 왕복, UTF-8 BOM 및 선행 공백 처리
  - `mikazuki_parser`: BOM·비유한 수치·중복 `LNK:1` 보존
  - `bms_exporter`: 오프셋, 연쇄 홀드/게이트, 0 오프셋, 정확 해상도 선택, `#TITLE` 인젝션 및 비유한 값 가드
  - `bundle_scanner`: 멀티바이트 UTF-8 난이도 라벨
  - `media_exporter`: 예약 장치명/금지 문자 파일명 정제, FSB5 무복사/`drain`, 텍스처 가드, 포맷 정규화
- **실제 게임 폴더 실측 (`H:\steam\steamapps\common\Sixtar Gate STARTRAIL`):**
  - 번들 277개 스캔 → **총 265곡(채보가 있는 번들만), 차트 2,247개**, 커버 264곡, 음원(`.bank`) 262곡 — 기존 **7,752 ms**, 2026-12-20 재측정 콜드 **60,185 ms** / 워밍 **841 ms**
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

- **`cargo build --release`로 실행 파일을 만들지 말 것.** 화면 파일이 빠져, 켜면 "localhost 연결을 거부했습니다"만 나온다(2026-12-31에 만든 것이 그랬다). `src/main.rs`가 컴파일 단계에서 막는다. 만든 뒤에는 창 제목만 보지 말고 목록이 뜨는지까지 볼 것.
- **패키징 결과물:** `publish\startrail-bms-viewer-rs.exe` (**11.79 MB** / `12,362,752 bytes`, 2026-12-26 재빌드)

> **쓰는 실행 파일은 `publish\startrail-bms-viewer-rs.exe`에 둔다(Git 제외, 2026-12-26):** `src-tauri\target`은 디스크를 정리할 때 통째로 지워져 EXE까지 두 번 사라졌다. 새로 빌드하면 `target\release`의 EXE를 `publish`로 복사한다.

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

## 노트를 놓는 격자 (2026-12-23)

- 노트와 BPM 변경은 한 마디 **768분할**에 반올림해 놓고, 줄 길이는 최대공약수로 줄인다(`src-tauri/src/bms_exporter.rs`의 `fine_tick`). 닷넷판 `BmsEventGrid.BasePos`와 같은 규칙이며, 두 판을 함께 고친다.
- 예전에는 192분할에 먼저 반올림하고 칸이 겹칠 때만 768분할을 썼다. 그래서 5·7연음처럼 격자 밖에 놓인 노트가 최대 1/384마디(BPM 120에서 5.2ms) 어긋났다. **192분할로 되돌리지 말 것.**
- 전체 2,247개 채보를 sxtg2 파서로 다시 읽은 비교: 못 찾은 노트 4 → 0개(최대 0.96ms). 거의 모든 채보가 원래 192분할에 맞아 다시 뽑지 않아도 된다.
- **왕복 대조(2026-12-24):** 2,247개 채보(노트 1,519,267개)를 sxtg2 모드와 STARTRAIL 모드 v2.14.0 해석기로 다시 읽었다. sxtg2는 모두 0.03ms 안에서 같고, STARTRAIL은 7개만 다르다. 모두 원본이 깨진 `alicein` 16과 `sense` 17_L의 길이 0 게이트·겹친 게이트라 고치지 않는다.
- 두 판 비교(2026-12-23): 2,247개 채보 중 2,245개가 두 판에서 완전히 같고, 둘은 이웃 칸 하나 차이다.
- 테스트: `grid_*` 포함 `cargo test --lib` 49개 통과. (2026-12-26 원자적 저장·FFmpeg 타임아웃 테스트 추가 후 **51/51** 통과)

## 곡 목록과 자켓 (2026-12-23)

- 왼쪽 목록은 리듬게임 곡 목록처럼 **맨 왼쪽에 자켓**이 온다. 자켓을 빼거나 글자만 있는 목록으로 되돌리지 말 것(사용자 요청). 닷넷판 `startrail-bms-viewer`도 같은 모양이다.
- 자켓 출처: `thumbnail_assets_all_*.bundle`의 `THUMB_<곡ID>`(256×256). 상세 화면의 16:9 커버와 다른 그림이다. 265곡 중 `waccamedley`만 썸네일이 없다.
- 제목 출처: `resources.assets`의 `SXGT_TextAsset - Data_Track`(정식 곡 표)과 `sharedassets0.assets`의 `LocalizeText - Item_Tracks`(곡 아이콘 이름). 둘 다 Lyrebird로 잠겨 있다. 두 곳에 모두 없는 약 40곡은 곡 ID로 보여 준다. 정식 표에 없는 83곡의 작곡가는 게임 폴더에 없다(잠긴 글 자료를 모두 풀어 확인, 2026-12-23). 난이도는 채보 이름(`SXGTBIN_03` → 3)에서 얻는다(`titles.rs`의 `chart_levels`). 정식 표가 있는 182곡 중 179곡에서 표와 같았고, `starlight`·`mystic`처럼 번호가 없는 채보는 뺀다.
- 채보가 없는 번들 12개(공용 그림·썸네일 묶음 등)는 곡이 아니므로 목록에서 뺐다(277줄 → 265곡).
- 화면에 보이는 제목·아티스트는 목록과 상세 제목에만 쓴다. BMS의 `#TITLE`과 추출 폴더 이름은 전과 같다.
- `src-tauri/src/jackets/`, `src/SongRow.tsx`, `src/song-row.css`는 `-rs` 뷰어 8곳이 함께 쓰는 같은 파일이다. **한 곳만 고치지 말 것.** 게임마다 다른 것은 자켓 위치(`JacketRef`)와 제목(`ListRow`)을 정하는 부분뿐이다.
- `src-tauri/src/texture_png.rs`(Unity 텍스처 → PNG)도 `-rs` 뷰어 일곱 곳(UNBEATABLE 제외)이 같은 파일을 쓴다. 텍스처 형식을 더하거나 고치면 일곱 곳에 함께 넣는다.
- `src-tauri/src/ffmpeg_runner.rs`(FFmpeg 찾기·변환·시간 제한)는 deflate·grc·muse-dash·stargazer·startrail·unbeatable 여섯 곳이 같은 파일을 쓴다. 시간을 넘겨 FFmpeg를 끈 뒤 stderr 스레드를 `join`하지 않는다. 껍데기 exe가 띄운 자식이 파이프를 쥐고 있으면 `join`이 끝나지 않아 시간 제한이 듣지 않는다(2026-12-31에 실제로 그랬다).
- 읽는 방식: 줄은 가상 목록이 아니라 `<img loading="lazy">`로 그린다. 보이는 줄의 그림을 `http://jacket.localhost/<곡 ID>`로 요청하면 `jackets::serve`가 작업자 2개로 읽는다. 방금 보인 것이 먼저고, 한 파일은 한 작업자만 연다. 번들은 풀지 않고 필요한 조각만 읽는다.
- 줄인 그림(짧은 변 112px PNG)은 `%LOCALAPPDATA%\hwa-bms-viewer-rs\jackets\startrail`에 남아 다음 실행 때 바로 나온다. 게임 파일의 크기나 수정 시각이 바뀌면 새로 읽고, 4000장을 넘으면 오래된 것부터 지운다. 폴더를 통째로 지워도 된다.
- 화면 배치: `.workspace`의 오른쪽 칸은 `minmax(0, 1fr)`이다. `1fr`로 두면 긴 BMS 줄이 칸을 창보다 넓게 밀어내 추출·복사·저장 버튼이 잘린다(DEFLATE에서 실제로 잘려 있었다).
- 자켓을 읽지 못하면 ♪ 칸으로 두고 목록·변환·추출은 그대로 돌아간다.
- 확인: 단위 시험 45개. 실제 게임 자료로 모든 곡의 제목·아티스트·자켓을 읽어 닷넷판과 대조했고, 앱을 띄워 목록·선택·체크·중간으로 바로 내리기를 확인했다.
  - 모든 곡 표로 뽑기: `$env:JACKET_ROWS="C:\경로\rows.tsv"; cargo test --release --lib -- --nocapture`

## info.json과 실패 판정 (2026-12-26)

- `info.json`은 음원·채보·자켓 가운데 하나라도 나왔거나 `info.json`만 뽑을 때만 만든다. 항상 만들면 음원과 채보가 모두 실패해도 파일이 하나 생겨 성공으로 표시된다(하루 동안 그랬다). 기준은 `deflate-bms-viewer-rs`와 같다.

## 감사·보강 기록 (2026-12-26)

- **원자적 파일 저장(`media_exporter::write_file_atomic`):** 음원뿐 아니라 커버 PNG·BMS·`info.json`·단건 `.bms` 저장(`save_text_file`) 모두 동일 디렉터리 임시 파일 기록 후 교체(`fs::rename`)하고 성공 시 가드 해제, 실패 시 임시 파일을 정리한다.
- **FFmpeg 타임아웃(`ffmpeg_runner::convert`, `CONVERT_TIMEOUT = 120s`):** 손상된 `.bank`/FSB5 입력에서 워커 스레드가 영구 정지하지 않도록 `stdin`/`stdout`을 `null`로 닫고 `stderr`만 최대 64 KiB 별도 스레드로 수집하며, 시간 초과 시 프로세스를 종료(`kill` + `wait`)하고 오류를 보고한다.
- **추가 경계 가드:** `texture_png::encode`의 `RGBA32` 분기 `try_reserve_exact` OOM 방어, `bms_exporter::bpm_key`의 `scaled <= 0.0` 거부(극소 양수 BPM의 `#BPMxx 0` 방지), `titles::parse_csv`의 EOF 끝 `\r` 제거.
- **검증:** `npm run build` 통과, `cargo test --lib` **51/51** 통과(실제 게임 폴더 테스트 포함), `cargo clippy --all-targets` 통과(비공유 파일 경고 0건; 공유 파일 `src-tauri/src/jackets/pixels.rs` 기존 경고 4건은 단독 수정 금지 원칙에 따라 유지).

## UI/UX · 비동기 IPC · 일괄 추출 최적화 (2026-12-31)

- **프론트엔드(`src/App.tsx`, `src/styles.css`):** `SongRow`에 `useCallback` 안정 핸들러(`onSelectId`/`onCheckId`) 전달, `searchBlobs` 메모이제이션 및 `.normalize("NFC").toLowerCase()` 적용, 검색어·BMS/원문 `<pre>`에 `useDeferredValue` 적용, 검색창 `Escape`/지우기 버튼(`X`) 추가, 곡 목록 `ArrowUp`/`ArrowDown` 키보드 탐색(`data-song-id` `scrollIntoView`), 상세 로드 `detailReqIdRef` 세대 가드 및 스캔 중 추출 중복 실행 방지(`loadingIndex`), `export-progress` 진행률 표시.
- **백엔드(`src-tauri/src/lib.rs`, `media_exporter.rs`):** `get_default_paths`, `save_text_file`, `open_folder`에 `#[tauri::command(async)]` 적용, `export_batch_with_progress`에 `rayon` 워커 상한(최대 4) 및 `export-progress` 쓰로틀링(80ms 간격 + 마지막 완료 즉시 전송) 추가. 모든 콘솔 외부 프로세스 `CREATE_NO_WINDOW`(`0x08000000`) 확인 완료.
