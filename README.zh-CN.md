[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> 本文是韩文 README 的翻译。

# startrail-bms-viewer-rs

**Sixtar Gate: STARTRAIL** 专用的 BMS · 封面图（16:9）· 音频提取查看器。
本项目是将基于 C#/.NET 10 + Avalonia 开发的 `startrail-bms-viewer` 移植到 **Tauri v2 + Rust + React** 的版本。

## 主要功能
- 从 `StreamingAssets\aa\StandaloneWindows64\*_assets_all_*.bundle` 中查找 `SXGTBIN_*` 谱面和 `<곡ID>_jacket` 封面图（16:9）（`곡ID` 即曲目 ID）。跳过 `adventure_*`、`localization*`、`common*` 资源包。
- 按 `Lyrebird.Encrypter` 的逆序解密加密谱面，还原为 `Mikazuki (#MKV::10000)` 原文。
- 从 `StreamingAssets\<곡ID>.bank`（FMOD）中提取 FSB5 音频，并用 FFmpeg 转换。
- 将谱面还原为 `#BMSEDITER_PROFILE startrail` 规格的 `.bms`。
- 支持曲目搜索与筛选（`전체`（全部）/ `차트 있음`（有谱面）/ `음원(.bank) 있음`（有 .bank 音频）/ `커버 있음`（有封面图））、按难度预览·复制·保存 BMS，以及查看解密后的 `#MKV` 原文。
- 可一次性导出勾选的曲目。可选择音频格式（`ogg` / `mp3` / `wav` / `flac`）和包含项（커버 PNG(16:9)（封面图 PNG，16:9）、전 난이도 BMS（全难度 BMS）、`info.json`、음원 태그·커버 임베딩（音频标签·嵌入封面）、한 폴더에 평탄 저장（平铺保存到同一文件夹））。
- 单个资源包最大约 98 MB，因此只部分读取头部和 SerializedFile 区段，以缩短扫描时间。

## BMS 转换规格
- `#BMSEDITER_PROFILE startrail`
- 通道：`11`、`12`、`13`、`14`、`15`、`18`
- 音符：普通长按 `02` / `03`，门 `04` / `05`（不含 `GateMarker`）
- 按每小节 192 tick 排布后，再用最大公约数化简。

## 技术栈
- Tauri 2（`tauri-plugin-dialog`）
- Rust：`rayon`、`lz4_flex`、`lzma-rs`、`texture2ddecoder`、`png`、`lofty`
- React 19 + TypeScript + Vite

UnityFS 资源包（LZ4/LZMA）、SerializedFile 和 TypeTree 均由 Rust 代码直接读取，无需外部工具。

## 环境要求
- Windows
- Node.js 和 npm
- Rust 工具链（`cargo`）和 Tauri v2 构建环境
- FFmpeg：用于音频转换。会查找 `C:\ffmpeg\bin\ffmpeg.exe` 或 `PATH` 中的 `ffmpeg.exe`。
- 游戏安装目录：应用会先查找默认路径，找不到时在应用中手动选择即可。

## 构建与运行
```powershell
npm install
npx tauri dev                 # 以开发模式运行
npx tauri build --no-bundle   # 生成 Release 单文件可执行程序
```
可执行文件会生成在 `src-tauri\target\release\startrail-bms-viewer-rs.exe`。

## 测试
```powershell
cd src-tauri
cargo test --release -- --nocapture
```
如果找不到游戏文件夹，将跳过针对实际游戏文件夹的测试。
