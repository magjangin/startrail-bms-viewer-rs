import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  Copy,
  Download,
  FolderOpen,
  RefreshCw,
  Save,
  Search,
  Sparkles,
} from "lucide-react";
import type {
  ExtractBatchResult,
  ExtractOptions,
  IndexResponse,
  SongDetailResponse,
} from "./types";

type FilterMode = "all" | "charts" | "audio" | "cover";

const FILTERS: ReadonlyArray<readonly [FilterMode, string]> = [
  ["all", "전체"],
  ["charts", "차트 있음"],
  ["audio", "음원(.bank) 있음"],
  ["cover", "커버 있음"],
];

const RESERVED_DEVICE_RE = /^(?:CON|PRN|AUX|NUL|(?:COM|LPT)[1-9\u00b9\u00b2\u00b3])$/i;

function sanitizeSaveFileName(name: string): string {
  let s = name.replace(/[<>:"/\\|?*\x00-\x1f\x7f]/g, "_");
  const chars = Array.from(s);
  if (chars.length > 120) {
    s = chars.slice(0, 120).join("");
  }
  s = s.trim().replace(/[. ]+$/, "");
  if (!s) s = "chart";
  const dotIdx = s.indexOf(".");
  const stem = (dotIdx === -1 ? s : s.slice(0, dotIdx)).trimEnd();
  if (RESERVED_DEVICE_RE.test(stem)) {
    s = dotIdx === -1 ? `${s}_` : `${s.slice(0, dotIdx)}_${s.slice(dotIdx)}`;
  }
  return s;
}

export default function App() {
  const [gamePath, setGamePath] = useState("");
  const [ffmpegPath, setFfmpegPath] = useState<string | null>(null);
  const [indexData, setIndexData] = useState<IndexResponse | null>(null);
  const [loadingIndex, setLoadingIndex] = useState(false);

  const [filterMode, setFilterMode] = useState<FilterMode>("all");
  const [query, setQuery] = useState("");
  const [checkedIds, setCheckedIds] = useState<Set<string>>(() => new Set());

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<SongDetailResponse | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [detailReloadTick, setDetailReloadTick] = useState(0);
  const [activeTab, setActiveTab] = useState<"bms" | "raw" | "extract">("bms");
  const [selectedChartIdx, setSelectedChartIdx] = useState(0);
  const indexReqIdRef = useRef(0);

  // 추출 설정
  const [outputDir, setOutputDir] = useState("H:\\STARTRAIL_Export_RS");
  const [formats, setFormats] = useState<string[]>(["ogg"]);
  const [includeCover, setIncludeCover] = useState(true);
  const [includeBms, setIncludeBms] = useState(true);
  const [includeInfo, setIncludeInfo] = useState(true);
  const [embedTags, setEmbedTags] = useState(true);
  const [flatLayout, setFlatLayout] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [savingBms, setSavingBms] = useState(false);
  const [lastExport, setLastExport] = useState<ExtractBatchResult | null>(null);

  const [statusNote, setStatusNote] = useState("준비됨");

  const runIndex = useCallback(
    async (overridePath?: string, isCancelled?: () => boolean) => {
      const reqId = ++indexReqIdRef.current;
      setLoadingIndex(true);
      setStatusNote("STARTRAIL Unity 번들 병렬 스캔 중...");
      try {
        const res = await invoke<IndexResponse>("load_library", {
          path: (overridePath ?? gamePath) || null,
        });
        if (isCancelled?.() || reqId !== indexReqIdRef.current) return;
        setIndexData(res);
        setCheckedIds(new Set());
        setDetail(null);
        setSelectedChartIdx(0);
        setStatusNote(
          `스캔 완료: ${res.totalSongs}곡 (${res.totalCharts}개 차트, 커버 ${res.coverSongs}곡, 음원 ${res.audioSongs}곡, 번들 ${res.bundleCount}개) — ${res.durationMs} ms`
        );
        if (res.songs.length > 0) {
          setSelectedId(res.songs[0].id);
          setDetailReloadTick((n) => n + 1);
        } else {
          setSelectedId(null);
        }
      } catch (e) {
        if (!isCancelled?.() && reqId === indexReqIdRef.current) {
          setStatusNote(`스캔 실패: ${String(e)}`);
        }
      } finally {
        if (!isCancelled?.() && reqId === indexReqIdRef.current) {
          setLoadingIndex(false);
        }
      }
    },
    [gamePath]
  );

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [defPath, ff] = await invoke<[string, string | null]>(
          "get_default_paths"
        );
        if (cancelled) return;
        setGamePath(defPath);
        setFfmpegPath(ff);
        await runIndex(defPath, () => cancelled);
      } catch (e) {
        if (!cancelled) setStatusNote(`초기화 실패: ${String(e)}`);
      }
    })();
    return () => {
      cancelled = true;
    };
    // 초기 마운트 시 1회만 기본 경로를 조회해 스캔한다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!selectedId) {
      setDetail(null);
      setLoadingDetail(false);
      return;
    }
    let cancelled = false;
    setDetail(null);
    setSelectedChartIdx(0);
    setLoadingDetail(true);
    void (async () => {
      try {
        const res = await invoke<SongDetailResponse>("load_song_detail", {
          id: selectedId,
        });
        if (!cancelled) {
          setDetail(res);
          setSelectedChartIdx(0);
          if (res.chartErrors.length > 0) {
            setStatusNote(
              `${res.chartErrors.length}개 차트를 읽지 못했습니다: ${res.chartErrors.join(" / ")}`
            );
          }
        }
      } catch (e) {
        if (!cancelled) setStatusNote(`곡 로드 실패: ${String(e)}`);
      } finally {
        if (!cancelled) setLoadingDetail(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedId, detailReloadTick]);

  const filteredSongs = useMemo(() => {
    if (!indexData) return [];
    const tokens = query
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean);
    return indexData.songs.filter((s) => {
      if (filterMode === "charts" && s.charts.length === 0) return false;
      if (filterMode === "audio" && !s.hasAudio) return false;
      if (filterMode === "cover" && !s.hasCover) return false;
      if (tokens.length === 0) return true;
      const blob = [
        s.id,
        s.title,
        ...s.charts.map((c) => `${c.name} ${c.difficultyLabel}`),
      ]
        .join(" ")
        .toLowerCase();
      return tokens.every((t) => blob.includes(t));
    });
  }, [indexData, filterMode, query]);

  const selectedSong = useMemo(() => {
    if (!indexData || !selectedId) return null;
    return indexData.songs.find((s) => s.id === selectedId) ?? null;
  }, [indexData, selectedId]);

  const activeChart = detail?.charts[selectedChartIdx] ?? null;

  const toggleCheck = (id: string) => {
    setCheckedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const checkAllVisible = () => {
    setCheckedIds((prev) => {
      const next = new Set(prev);
      for (const s of filteredSongs) next.add(s.id);
      return next;
    });
  };

  const uncheckAll = () => setCheckedIds(new Set());

  const toggleFormat = (fmt: string) => {
    setFormats((prev) =>
      prev.includes(fmt) ? prev.filter((x) => x !== fmt) : [...prev, fmt]
    );
  };

  const handleBrowseGame = async () => {
    try {
      const picked = await open({
        title: "Sixtar Gate: STARTRAIL 게임 폴더 선택",
        directory: true,
        multiple: false,
      });
      if (typeof picked === "string" && picked) {
        setGamePath(picked);
        await runIndex(picked);
      }
    } catch (e) {
      setStatusNote(`폴더 선택 실패: ${String(e)}`);
    }
  };

  const handleBrowseOut = async () => {
    try {
      const picked = await open({
        title: "추출할 출력 폴더 선택",
        directory: true,
        multiple: false,
      });
      if (typeof picked === "string" && picked) {
        setOutputDir(picked);
      }
    } catch (e) {
      setStatusNote(`출력 폴더 선택 실패: ${String(e)}`);
    }
  };

  const handleCopyBms = async () => {
    if (!activeChart) return;
    try {
      await navigator.clipboard.writeText(activeChart.bmsText);
      setStatusNote(`BMS 클립보드 복사 완료 (${activeChart.name})`);
    } catch (e) {
      setStatusNote(`클립보드 복사 실패: ${String(e)}`);
    }
  };

  const handleSaveBms = async () => {
    if (!activeChart || !selectedSong || savingBms) return;
    setSavingBms(true);
    try {
      const safeName = sanitizeSaveFileName(activeChart.name);
      const target = await save({
        defaultPath: `${safeName}.bms`,
        filters: [{ name: "BMS Chart", extensions: ["bms"] }],
      });
      if (!target) return;
      const bytes = await invoke<number>("save_text_file", {
        path: target,
        content: activeChart.bmsText,
      });
      setStatusNote(`BMS 저장 완료 → ${target} (${bytes.toLocaleString()} B)`);
    } catch (e) {
      setStatusNote(`BMS 저장 실패: ${String(e)}`);
    } finally {
      setSavingBms(false);
    }
  };

  const handleOpenOutDir = async () => {
    try {
      await invoke("open_folder", { path: outputDir });
    } catch (e) {
      setStatusNote(`폴더 열기 실패: ${String(e)}`);
    }
  };

  const handleExtract = async () => {
    if (exporting) return;
    const ids =
      checkedIds.size > 0
        ? Array.from(checkedIds)
        : selectedId
        ? [selectedId]
        : [];
    if (ids.length === 0) {
      setStatusNote("추출할 곡을 선택하거나 체크하세요.");
      return;
    }
    setExporting(true);
    setActiveTab("extract");
    setStatusNote(`${ids.length}곡 병렬 추출 중...`);
    try {
      const options: ExtractOptions = {
        formats,
        includeCover,
        includeBms,
        includeInfo,
        embedTags,
        flatLayout,
      };
      const res = await invoke<ExtractBatchResult>("export_songs", {
        ids,
        outputDir,
        options,
      });
      setLastExport(res);
      setStatusNote(
        `추출 완료: 성공 ${res.succeeded} / 실패 ${res.failed} (${res.durationMs} ms) → ${outputDir}`
      );
    } catch (e) {
      setStatusNote(`추출 실패: ${String(e)}`);
    } finally {
      setExporting(false);
    }
  };

  const extractLabel =
    checkedIds.size > 0
      ? `체크한 ${checkedIds.size}곡 추출`
      : selectedSong
      ? "선택한 1곡 추출"
      : "추출";

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <Sparkles size={19} color="#60a5fa" />
          <span className="brand-title">STARTRAIL BMS Viewer RS</span>
          <span className="brand-pill">Tauri v2 · Rust</span>
          {indexData && (
            <span className="brand-pill">{indexData.durationMs} ms</span>
          )}
        </div>

        <div className="path-bar">
          <input
            className="text-input"
            value={gamePath}
            onChange={(e) => setGamePath(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !loadingIndex) void runIndex();
            }}
            placeholder="Sixtar Gate: STARTRAIL 게임 설치 폴더 경로"
          />
          <button
            className="btn"
            onClick={() => void handleBrowseGame()}
            disabled={loadingIndex}
          >
            <FolderOpen size={14} />
            폴더
          </button>
          <button
            className="btn"
            onClick={() => void runIndex()}
            disabled={loadingIndex}
          >
            <RefreshCw size={14} className={loadingIndex ? "spin" : ""} />
            스캔
          </button>
        </div>

        <button
          className="btn btn-primary"
          onClick={() => void handleExtract()}
          disabled={exporting || (!selectedId && checkedIds.size === 0)}
        >
          <Download size={14} />
          {exporting ? "추출 중..." : extractLabel}
        </button>
      </header>

      <main className="workspace">
        <section className="left-pane">
          <div className="left-controls">
            <div className="search-box">
              <Search size={14} color="#8b9bb4" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="곡 ID, SXGTBIN 차트명 검색..."
              />
            </div>

            <div className="filter-pills">
              {FILTERS.map(([key, label]) => (
                <button
                  key={key}
                  className={`pill ${filterMode === key ? "active" : ""}`}
                  onClick={() => setFilterMode(key)}
                >
                  {label}
                </button>
              ))}
            </div>

            <div className="bulk-row">
              <span>
                표시 {filteredSongs.length} / 전체 {indexData?.totalSongs ?? 0}{" "}
                (체크 {checkedIds.size})
              </span>
              <div style={{ display: "flex", gap: 6 }}>
                <button
                  className="btn"
                  style={{ padding: "3px 8px" }}
                  onClick={checkAllVisible}
                >
                  보이는 곡 전체 체크
                </button>
                <button
                  className="btn"
                  style={{ padding: "3px 8px" }}
                  onClick={uncheckAll}
                >
                  체크 해제
                </button>
              </div>
            </div>
          </div>

          <div className="song-list">
            {filteredSongs.map((s) => (
              <div
                key={s.id}
                className={`song-row ${selectedId === s.id ? "selected" : ""}`}
                onClick={() => setSelectedId(s.id)}
              >
                <input
                  type="checkbox"
                  checked={checkedIds.has(s.id)}
                  onClick={(e) => e.stopPropagation()}
                  onChange={() => toggleCheck(s.id)}
                />
                <div style={{ minWidth: 0 }}>
                  <div className="song-title">{s.title}</div>
                  <div className="song-meta">
                    {s.charts.length > 0
                      ? s.charts.map((c) => c.difficultyLabel).join(" / ")
                      : "차트 없음"}
                  </div>
                </div>
                <div className="badge-group">
                  <span className="badge badge-sky">{s.charts.length}차트</span>
                  {s.hasCover && (
                    <span className="badge badge-violet">16:9</span>
                  )}
                  {s.hasAudio && (
                    <span className="badge badge-green">BANK</span>
                  )}
                </div>
              </div>
            ))}
          </div>
        </section>

        <section className="right-pane">
          {selectedSong && (
            <div className="detail-header">
              <div className="cover-box">
                {detail?.coverDataUrl ? (
                  <img src={detail.coverDataUrl} alt={selectedSong.title} />
                ) : (
                  <span>NO COVER</span>
                )}
              </div>
              <div style={{ flex: 1, minWidth: 0 }}>
                <div style={{ fontSize: 16, fontWeight: 700 }}>
                  {selectedSong.title}
                </div>
                <div style={{ color: "#8b9bb4", marginTop: 4, fontSize: 12 }}>
                  차트 {selectedSong.charts.length}개 · 커버(16:9){" "}
                  {selectedSong.hasCover ? "O" : "X"} · 음원(.bank){" "}
                  {selectedSong.hasAudio ? "O" : "X"}
                </div>
                <div style={{ color: "#8b9bb4", marginTop: 3, fontSize: 11 }}>
                  프로필: <code>#BMSEDITER_PROFILE startrail</code> · Lyrebird
                  복호화 + Mikazuki 파서
                  {detail ? ` · 로드 ${detail.loadMs} ms` : ""}
                </div>
              </div>
            </div>
          )}

          <div className="tab-bar">
            <div className="tabs">
              <button
                className={`tab-btn ${activeTab === "bms" ? "active" : ""}`}
                onClick={() => setActiveTab("bms")}
              >
                변환된 BMS ({detail?.charts.length ?? 0})
              </button>
              <button
                className={`tab-btn ${activeTab === "raw" ? "active" : ""}`}
                onClick={() => setActiveTab("raw")}
              >
                복호화 원문 (#MKV)
              </button>
              <button
                className={`tab-btn ${activeTab === "extract" ? "active" : ""}`}
                onClick={() => setActiveTab("extract")}
              >
                추출 설정
              </button>
            </div>
            {activeTab === "bms" && !loadingDetail && activeChart && (
              <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <button className="btn" onClick={() => void handleCopyBms()}>
                  <Copy size={13} />
                  BMS 복사
                </button>
                <button
                  className="btn btn-primary"
                  onClick={() => void handleSaveBms()}
                  disabled={exporting || savingBms}
                >
                  <Save size={13} />
                  .bms 저장
                </button>
              </div>
            )}
          </div>

          <div className="tab-body">
            {activeTab === "bms" && (
              <>
                {loadingDetail && (
                  <div style={{ color: "#8b9bb4" }}>
                    번들에서 SXGTBIN 차트 복호화 및 Mikazuki 파싱 중...
                  </div>
                )}
                {!loadingDetail && detail && detail.chartErrors.length > 0 && (
                  <div className="notice-box notice-error">
                    {detail.chartErrors.length}개 차트를 읽지 못했습니다:
                    {detail.chartErrors.map((err) => `\n· ${err}`).join("")}
                  </div>
                )}
                {!loadingDetail && detail && detail.charts.length === 0 && (
                  <div style={{ color: "#8b9bb4", padding: 20 }}>
                    표시할 채보 데이터가 없습니다.
                  </div>
                )}
                {!loadingDetail && activeChart && (
                  <>
                    <div className="diff-bar">
                      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                        {detail!.charts.map((c, idx) => (
                          <button
                            key={`${c.name}-${idx}`}
                            className={`pill ${
                              selectedChartIdx === idx ? "active" : ""
                            }`}
                            onClick={() => setSelectedChartIdx(idx)}
                          >
                            {c.difficultyLabel} · {c.noteCount}노트
                            {c.bmsWarnings.length > 0 ? " · 경고" : ""}
                          </button>
                        ))}
                      </div>
                      <div style={{ fontSize: 11, color: "#8b9bb4" }}>
                        BPM{" "}
                        {activeChart.initialBpm
                          .toFixed(2)
                          .replace(/\.?0+$/, "")}
                        {activeChart.bpmChangeCount > 0
                          ? ` (변속 ${activeChart.bpmChangeCount}회)`
                          : ""}{" "}
                        · 길이 {activeChart.durationSec.toFixed(1)}초 · 레인{" "}
                        {activeChart.laneCount} · 최대 마디 #
                        {activeChart.maxMeasure}
                      </div>
                    </div>

                    <div className="stats-strip">
                      <span>
                        노트 {activeChart.noteCount} (탭 {activeChart.tapCount} ·
                        홀드 {activeChart.holdCount} · 게이트{" "}
                        {activeChart.gateCount})
                      </span>
                      <span>
                        채널: Ch11({activeChart.channelCounts["11"] ?? 0}) /
                        Ch12({activeChart.channelCounts["12"] ?? 0}) / Ch13(
                        {activeChart.channelCounts["13"] ?? 0}) / Ch14(
                        {activeChart.channelCounts["14"] ?? 0}) / Ch15(
                        {activeChart.channelCounts["15"] ?? 0}) / Ch18(
                        {activeChart.channelCounts["18"] ?? 0})
                        {(activeChart.channelCounts["16"] ?? 0) > 0
                          ? ` / Ch16(${activeChart.channelCounts["16"]})`
                          : ""}
                      </span>
                    </div>

                    {activeChart.bmsWarnings.length > 0 && (
                      <div className="notice-box">
                        {activeChart.bmsWarnings.join("\n")}
                      </div>
                    )}

                    <pre className="bms-viewer">{activeChart.bmsText}</pre>
                  </>
                )}
              </>
            )}

            {activeTab === "raw" && (
              <>
                {loadingDetail && (
                  <div style={{ color: "#8b9bb4" }}>
                    번들에서 SXGTBIN 차트 복호화 및 Mikazuki 파싱 중...
                  </div>
                )}
                {!loadingDetail && detail && detail.charts.length === 0 && (
                  <div style={{ color: "#8b9bb4", padding: 20 }}>
                    표시할 복호화 원문이 없습니다.
                  </div>
                )}
                {!loadingDetail && activeChart && (
                  <pre className="bms-viewer">{activeChart.rawPreviewText}</pre>
                )}
              </>
            )}

            {activeTab === "extract" && (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <div className="settings-card">
                  <div style={{ fontWeight: 700 }}>저장 폴더</div>
                  <div style={{ display: "flex", gap: 8 }}>
                    <input
                      className="text-input"
                      value={outputDir}
                      onChange={(e) => setOutputDir(e.target.value)}
                    />
                    <button
                      className="btn"
                      onClick={() => void handleBrowseOut()}
                    >
                      <FolderOpen size={14} />
                      찾아보기
                    </button>
                    <button
                      className="btn"
                      onClick={() => void handleOpenOutDir()}
                    >
                      열기
                    </button>
                  </div>
                  <div
                    style={{
                      fontSize: 11,
                      color: ffmpegPath ? "#34d399" : "#fbbf24",
                    }}
                  >
                    FFmpeg:{" "}
                    {ffmpegPath ??
                      "찾지 못함 (C:\\ffmpeg\\bin 또는 PATH 필요)"}
                  </div>
                </div>

                <div className="settings-card">
                  <div style={{ fontWeight: 700 }}>음원 포맷 (.bank FSB5)</div>
                  <div className="check-grid">
                    {(["ogg", "mp3", "wav", "flac"] as const).map((fmt) => (
                      <label key={fmt} className="check-label">
                        <input
                          type="checkbox"
                          checked={formats.includes(fmt)}
                          onChange={() => toggleFormat(fmt)}
                        />
                        {fmt.toUpperCase()}
                      </label>
                    ))}
                  </div>

                  <div style={{ fontWeight: 700, marginTop: 4 }}>
                    포함 내용 및 레이아웃
                  </div>
                  <div className="check-grid">
                    <label className="check-label">
                      <input
                        type="checkbox"
                        checked={includeCover}
                        onChange={(e) => setIncludeCover(e.target.checked)}
                      />
                      커버 PNG (16:9)
                    </label>
                    <label className="check-label">
                      <input
                        type="checkbox"
                        checked={includeBms}
                        onChange={(e) => setIncludeBms(e.target.checked)}
                      />
                      전 난이도 BMS
                    </label>
                    <label className="check-label">
                      <input
                        type="checkbox"
                        checked={includeInfo}
                        onChange={(e) => setIncludeInfo(e.target.checked)}
                      />
                      info.json
                    </label>
                    <label className="check-label">
                      <input
                        type="checkbox"
                        checked={embedTags}
                        onChange={(e) => setEmbedTags(e.target.checked)}
                      />
                      음원 태그·커버 임베딩
                    </label>
                    <label className="check-label">
                      <input
                        type="checkbox"
                        checked={flatLayout}
                        onChange={(e) => setFlatLayout(e.target.checked)}
                      />
                      한 폴더에 평탄 저장
                    </label>
                  </div>
                </div>

                {lastExport && (
                  <div className="settings-card">
                    <div style={{ fontWeight: 700 }}>
                      최근 추출 결과: 성공 {lastExport.succeeded} / 실패{" "}
                      {lastExport.failed} ({lastExport.durationMs} ms)
                    </div>
                    <pre className="bms-viewer" style={{ maxHeight: 240 }}>
                      {lastExport.results
                        .map(
                          (r) =>
                            `[${r.error ? "FAIL" : "OK"}] ${r.title} → 파일 ${
                              r.exportedFiles.length
                            }개 (BMS ${r.bmsCount})${
                              r.error ? `\n    오류: ${r.error}` : ""
                            }${
                              r.warnings.length > 0
                                ? `\n    경고: ${r.warnings.join("; ")}`
                                : ""
                            }`
                        )
                        .join("\n")}
                    </pre>
                  </div>
                )}
              </div>
            )}
          </div>
        </section>
      </main>

      <footer className="statusbar">
        <span>{statusNote}</span>
        <span>
          총 {indexData?.totalSongs ?? 0}곡 · 차트 {indexData?.totalCharts ?? 0}
          개 · 번들 {indexData?.bundleCount ?? 0}개
        </span>
      </footer>
    </div>
  );
}
