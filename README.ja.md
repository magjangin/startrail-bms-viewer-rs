[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> この文書は韓国語 README の翻訳です。

# startrail-bms-viewer-rs

**Sixtar Gate: STARTRAIL** 専用の BMS・カバーアート（16:9）・音源抽出ビューアです。
C#/.NET 10 + Avalonia で作られた `startrail-bms-viewer` を **Tauri v2 + Rust + React** に移植したバージョンです。

## 主な機能
- `StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle` から `SXGTBIN_*` 譜面と `<曲ID>_jacket` カバーアート（16:9）を探します。`adventure_*`、`localization*`、`common*` バンドルはスキップします。
- 暗号化された譜面を `Lyrebird.Encrypter` の逆の手順で復号し、`Mikazuki (#MKV::10000)` の原文に戻します。
- `StreamingAssets\<曲ID>.bank`（FMOD）から FSB5 音源を取り出し、FFmpeg で変換します。
- 譜面を `#BMSEDITER_PROFILE startrail` 仕様の `.bms` に戻します。
- 楽曲の検索・フィルター（`전체`（すべて） / `차트 있음`（譜面あり） / `음원(.bank) 있음`（音源（.bank）あり） / `커버 있음`（カバーアートあり））、難易度別の BMS プレビュー・コピー・保存、復号した `#MKV` 原文の表示に対応しています。
- チェックした楽曲を一括で抽出します。音源形式（`ogg` / `mp3` / `wav` / `flac`）と含める項目（`커버 PNG(16:9)`（カバーアート PNG（16:9））、`전 난이도 BMS`（全難易度の BMS）、`info.json`、`음원 태그·커버 임베딩`（音源タグ・カバーアートの埋め込み）、`한 폴더에 평탄 저장`（1 つのフォルダにフラットに保存））を選べます。
- バンドル 1 つが最大約 98 MB と大きいため、ヘッダーと SerializedFile の区間だけを部分的に読み込んでスキャン時間を短縮しました。

## BMS 変換仕様
- `#BMSEDITER_PROFILE startrail`
- チャンネル: `11`、`12`、`13`、`14`、`15`、`18`
- ノーツ: 通常ホールド `02` / `03`、ゲート `04` / `05`（`GateMarker` は除外）
- 1 小節あたり 192 ティックで配置したあと、最大公約数で約分します。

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
