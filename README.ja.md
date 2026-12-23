[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> この文書は韓国語 README の翻訳です。

# startrail-bms-viewer-rs

**Sixtar Gate: STARTRAIL** 専用の BMS・カバーアート（16:9）・音源抽出ビューアです。
C#/.NET 10 + Avalonia で作られた `startrail-bms-viewer` を **Tauri v2 + Rust + React** に移植したバージョンです。

## 主な機能
- 曲リスト：ゲーム画面のように左端にジャケットを表示し、曲名・アーティスト・難易度も並びます。曲名・アーティスト・IDで検索できます。
- `StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle` から `SXGTBIN_*` 譜面と `<曲ID>_jacket` カバーアート（16:9）を探します。`adventure_*`、`localization*`、`common*` バンドルはスキップします。
- 暗号化された譜面を `Lyrebird.Encrypter` の逆の手順で復号し、`Mikazuki (#MKV::10000)` の原文に戻します。
- `StreamingAssets\<曲ID>.bank`（FMOD）から FSB5 音源を取り出し、FFmpeg で変換します。
- 譜面を `#BMSEDITER_PROFILE startrail` 仕様の `.bms` に戻します。
- 楽曲の検索・フィルター（`전체`（すべて） / `차트 있음`（譜面あり） / `음원(.bank) 있음`（音源（.bank）あり） / `커버 있음`（カバーアートあり））、難易度別の BMS プレビュー・コピー・保存、復号した `#MKV` 原文の表示に対応しています。
- チェックした楽曲を一括で抽出します。音源形式（`ogg` / `mp3` / `wav` / `flac`）と含める項目（`커버 PNG(16:9)`（カバーアート PNG（16:9））、`전 난이도 BMS`（全難易度の BMS）、`info.json`、`음원 태그·커버 임베딩`（音源タグ・カバーアートの埋め込み）、`한 폴더에 평탄 저장`（1 つのフォルダにフラットに保存））を選べます。
- バンドル 1 つが最大約 98 MB と大きいため、ヘッダーと SerializedFile の区間だけを部分的に読み込んでスキャン時間を短縮しました。

## BMS 変換仕様
- `#BMSEDITER_PROFILE startrail`
- チャンネル: `16` LL、`11` L、`12` R、`13` RR、`14` LT、`15` RT、`18` GATE（sxtg2 モッドが読むレーンと同じ）
- ノーツ: 通常 `01`、ホールド `02` / `03`、ゲート開閉 `04` / `05`（`GateMarker`。鍵盤ノートと重ならないチャンネルに置く）。小節線・演出マーカーは除外
- 1 小節あたり 768 ティックで配置したあと、最大公約数で約分します。

## BMS 出力ルール
- **オフセット:** Mikazuki の `#TPO::VAL`（ms）を小節 0 が始まる音源時刻とみなします（パーサーの時間モデルと同じ）。 この時刻を `T0` 秒とすると、`#BMSEDITER_PROFILE` の直後に `#BMSEDITER_OFFSET <-T0×1000>`（ms、小数 4 桁まで、0 なら省略）を書きます。エディタではチャート時間 = 音源時間 + ms/1000 なので、すべてのノートでチャート時間 − 音源時間が同じ値になります。小節 0 より前のノートがある場合は整数小節のリードインを付け、オフセットに反映します。
- **重なりの処理:** 同じチャンネル・同じ位置のイベントは上書きしません。重なる場合（同時ノート、ホールド終端 = 次のホールド始点）はホールド終端マーカーをその場に残し、もう一方を 1/768 小節隣の空き位置へ移します。空きがない場合のみ統合し、件数を警告で表示します。
- **BPM テーブル:** 1e-6 単位で同じ値をまとめ、`#BPM01`..`#BPMFF`（255 個）まで書きます。収まらない変更は件数を警告で表示します。
- **警告・エラー表示:** 変換警告は BMS タブの黄色いボックスと抽出ログに、読み込めなかった譜面は赤いボックスとステータスバーに理由付きで表示されます。
- **ファイル名:** 禁止文字（`<>:"/\|?*`）と制御文字は `_` に置き換え、120 文字で切ってから末尾の空白・ピリオドを削除します。`CON`・`PRN`・`AUX`・`NUL`・`COM1`–`COM9`・`LPT1`–`LPT9`（大文字小文字・拡張子を問わない）には `_` を付け、1 回の抽出内で重複する名前には番号を付けます。
- **入力安全ガード:** `#TITLE`・譜面名の改行・制御文字は空白に置き換えてヘッダーインジェクションを防ぎ、Lyrebird/Mikazuki の先頭 UTF-8 BOM、非有限（`NaN`/`Infinity`）な BPM・オフセット・拍、重複 `LNK:1` ホールド始点の欠落を防ぎます。曲詳細の読み込みと一括抽出では、同じバンドルのカバーと譜面を 1 回だけ開いて処理します。

## 既知の制限
- `#TPO::VAL` の符号と基準点はパーサーモデル（音源開始基準、正 = 遅れて開始）に従います。実際のゲーム音源での同期検証はまだ行っていません。
- 1/768 小節ずらしたイベントは本来の位置と最大約 1/768 小節（120 BPM で約 2.6 ms）ずれます。同じレーンの同時ノートは、わずかにずれた 2 つのノートになります。
- BPM の種類が 255 を超えると、超過分の変更は出力されず警告のみ表示されます。

## 技術スタック
- Tauri 2（`tauri-plugin-dialog`）
- Rust: `rayon`, `lz4_flex`, `lzma-rs`, `texture2ddecoder`, `png`, `lofty`
- React 19 + TypeScript + Vite

UnityFS バンドル（LZ4/LZMA）、SerializedFile、TypeTree は外部ツールを使わず、Rust のコードで直接読み込みます。

## 必要環境
- Windows
- Node.js と npm
- Rust ツールチェーン（`cargo`）と Tauri v2 のビルド環境
- FFmpeg: 音源の変換に使います。`C:\ffmpeg\bin\ffmpeg.exe` または `PATH` 上にある `ffmpeg.exe` を探します。
- ゲームのインストールフォルダ: アプリが既定のパスを先に探します。見つからない場合は、アプリ上で直接選択してください。

## ビルドと実行
```powershell
npm install
npx tauri dev                 # 開発モードで実行
npx tauri build --no-bundle   # Release の単一実行ファイルを作成
```
実行ファイルは `src-tauri\target\release\startrail-bms-viewer-rs.exe` に作成されます。

## テスト
```powershell
cd src-tauri
cargo test --release -- --nocapture
```
ゲームフォルダが見つからない場合、実際のゲームフォルダを使うテストはスキップされます。
