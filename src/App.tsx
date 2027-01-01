import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  Copy,
  Download,
  FolderOpen,
  RefreshCw,
  Save,
  Search,
  Sparkles,
  X,
} from "lucide-react";
import { byTitle, fullTitle, SongRow } from "./SongRow";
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

interface ExportProgress {
  completed: number;
  total: number;
  succeeded: number;
  failed: number;
}

const RESERVED_DEVICE_RE = /^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(?:COM|LPT)[1-9\u00b9\u00b2\u00b3])$/i;
const MAX_EXPORT_LOG_ITEMS = 200;
const DETAIL_REPEAT_DEBOUNCE_MS = 120;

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
  const detailReqIdRef = useRef(0);
  const deferDetailRef = useRef(false);
  const scrollRafRef = useRef<number | null>(null);
  const exportingRef = useRef(false);
  const savingRef = useRef(false);
  const songListRef = useRef<HTMLDivElement | null>(null);
  const filteredSongsRef = useRef<IndexResponse["songs"]>([]);
  const selectedIdRef = useRef<string | null>(null);

  // 추출 설정
  const [outputDir, setOutputDir] = useState("H:\\STARTRAIL_Export_RS");
  const [formats, setFormats] = useState<string[]>(["ogg"]);
  const [includeCover, setIncludeCover] = useState(true);
  const [includeBms, setIncludeBms] = useState(true);
  const [includeInfo, setIncludeInfo] = useState(true);
  const [embedTags, setEmbedTags] = useState(true);
  const [flatLayout, setFlatLayout] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [exportProgress, setExportProgress] = useState<ExportProgress | null>(null);
  const [savingBms, setSavingBms] = useState(false);
  const [lastExport, setLastExport] = useState<ExtractBatchResult | null>(null);

  const [statusNote, setStatusNote] = useState("준비됨");

  const runIndex = useCallback(
    async (overridePath?: string, isCancelled?: () => boolean) => {
      if (exportingRef.current) return;
      const reqId = ++indexReqIdRef.current;
      detailReqIdRef.current += 1;
      deferDetailRef.current = false;
      setLoadingIndex(true);
      setStatusNote("STARTRAIL Unity 번들 병렬 스캔 중...");
      try {
        const res = await invoke<IndexResponse>("load_library", {
          path: (overridePath ?? gamePath) || null,
        });
        if (isCancelled?.() || reqId !== indexReqIdRef.current) return;
        res.songs.sort(byTitle);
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
          setLoadingDetail(false);
        }
      } catch (e) {
        if (!isCancelled?.() && reqId === indexReqIdRef.current) {
          setStatusNote(`스캔 실패: ${String(e)}`);
          // 스캔을 시작할 때 읽던 곡 상세를 버렸다. 목록은 그대로 남으니 다시 읽지 않으면 "읽는 중"에서 멈춘다.
          setDetailReloadTick((n) => n + 1);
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
    const reqId = ++detailReqIdRef.current;
    const shouldDefer = deferDetailRef.current;
    deferDetailRef.current = false;
    if (!selectedId) {
      setDetail(null);
      setLoadingDetail(false);
      return;
    }
    let cancelled = false;
    let timer: number | null = null;
    setDetail(null);
    setSelectedChartIdx(0);
    setLoadingDetail(true);
    const runFetch = async () => {
      try {
        const res = await invoke<SongDetailResponse>("load_song_detail", {
          id: selectedId,
        });
        if (!cancelled && reqId === detailReqIdRef.current) {
          setDetail(res);
          setSelectedChartIdx(0);
          if (res.chartErrors.length > 0) {
            setStatusNote(
              `${res.chartErrors.length}개 차트를 읽지 못했습니다: ${res.chartErrors.join(" / ")}`
            );
          }
        }
      } catch (e) {
        if (!cancelled && reqId === detailReqIdRef.current) setStatusNote(`곡 로드 실패: ${String(e)}`);
      } finally {
        if (!cancelled && reqId === detailReqIdRef.current) setLoadingDetail(false);
      }
    };
    if (shouldDefer) {
      timer = window.setTimeout(() => {
        timer = null;
        void runFetch();
      }, DETAIL_REPEAT_DEBOUNCE_MS);
    } else {
      void runFetch();
    }
    return () => {
      cancelled = true;
      detailReqIdRef.current += 1;
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [selectedId, detailReloadTick]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<ExportProgress>("export-progress", (event) => {
      if (disposed || !exportingRef.current) return;
      const p = event.payload;
      setExportProgress(p);
      setStatusNote(
        `병렬 추출 중... ${p.completed}/${p.total} (성공 ${p.succeeded} / 실패 ${p.failed})`
      );
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        // 진행률 이벤트 구독 실패 시에도 추출 자체는 정상 동작한다.
      });
    return () => {
      disposed = true;
      unlisten?.();
      indexReqIdRef.current += 1;
    };
  }, []);

  const searchBlobs = useMemo(() => {
    const map = new Map<string, string>();
    if (!indexData) return map;
    for (const s of indexData.songs) {
      map.set(
        s.id,
        [
          s.id,
          s.title,
          s.row.title,
          s.row.artist ?? "",
          ...s.charts.map((c) => `${c.name} ${c.difficultyLabel}`),
        ]
          .join(" ")
          .normalize("NFC")
          .toLowerCase()
      );
    }
    return map;
  }, [indexData]);

  const deferredQuery = useDeferredValue(query);

  const filteredSongs = useMemo(() => {
    if (!indexData) return [];
    const tokens = deferredQuery
      .normalize("NFC")
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean);
    return indexData.songs.filter((s) => {
      if (filterMode === "charts" && s.charts.length === 0) return false;
      if (filterMode === "audio" && !s.hasAudio) return false;
      if (filterMode === "cover" && !s.hasCover) return false;
      if (tokens.length === 0) return true;
      const blob = searchBlobs.get(s.id) ?? "";
      return tokens.every((t) => blob.includes(t));
    });
  }, [indexData, searchBlobs, filterMode, deferredQuery]);

  filteredSongsRef.current = filteredSongs;
  selectedIdRef.current = selectedId;

  const selectedSong = useMemo(() => {
    if (!indexData || !selectedId) return null;
    return indexData.songs.find((s) => s.id === selectedId) ?? null;
  }, [indexData, selectedId]);

  const activeDetail = detail && detail.id === selectedId ? detail : null;
  const activeChart = activeDetail?.charts[selectedChartIdx] ?? null;
  const deferredBmsText = useDeferredValue(activeChart?.bmsText ?? "");
  const deferredRawText = useDeferredValue(activeChart?.rawPreviewText ?? "");

  const lastExportLog = useMemo(() => {
    if (!lastExport) return "";
    const failed = lastExport.results.filter((r) => r.error);
    const ok = lastExport.results.filter((r) => !r.error);
    const ordered = [...failed, ...ok];
    const shown = ordered.slice(0, MAX_EXPORT_LOG_ITEMS);
    const hidden = ordered.length - shown.length;
    const lines = shown.map(
      (r) =>
        `[${r.error ? "FAIL" : "OK"}] ${r.title} → 파일 ${
          r.exportedFiles.length
        }개 (BMS ${r.bmsCount})${r.error ? `\n    오류: ${r.error}` : ""}${
          r.warnings.length > 0 ? `\n    경고: ${r.warnings.join("; ")}` : ""
        }`
    );
    if (hidden > 0) {
      lines.push(`... 외 ${hidden}건 생략 (전체 ${ordered.length}건, 실패 항목 우선 표시)`);
    }
    return lines.join("\n");
  }, [lastExport]);

  const handleSelectSong = useCallback((id: string) => {
    deferDetailRef.current = false;
    setSelectedId(id);
  }, []);

  const toggleCheck = useCallback((id: string) => {
    setCheckedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
      const target = e.target as HTMLElement | null;
      const active = document.activeElement as HTMLElement | null;
      for (const el of [target, active]) {
        if (!el) continue;
        const tag = el.tagName;
        if (
          tag === "INPUT" ||
          tag === "TEXTAREA" ||
          tag === "SELECT" ||
          el.isContentEditable
        ) {
          return;
        }
      }
      const list = filteredSongsRef.current;
      if (list.length === 0) return;
      e.preventDefault();
      const curIdx = list.findIndex((s) => s.id === selectedIdRef.current);
      let nextIdx: number;
      if (curIdx === -1) {
        nextIdx = e.key === "ArrowDown" ? 0 : list.length - 1;
      } else {
        nextIdx =
          e.key === "ArrowDown"
            ? Math.min(list.length - 1, curIdx + 1)
            : Math.max(0, curIdx - 1);
      }
      const nextId = list[nextIdx].id;
      const refocusRow = Boolean(target?.classList.contains("song-row"));
      if (nextId !== selectedIdRef.current) {
        deferDetailRef.current = e.repeat;
        setSelectedId(nextId);
      }
      if (scrollRafRef.current !== null) {
        cancelAnimationFrame(scrollRafRef.current);
      }
      scrollRafRef.current = requestAnimationFrame(() => {
        scrollRafRef.current = null;
        const nextEl = songListRef.current?.querySelector<HTMLElement>(
          `[data-song-id="${CSS.escape(nextId)}"]`
        );
        nextEl?.scrollIntoView({ block: "nearest" });
        if (refocusRow) {
          nextEl?.focus({ preventScroll: true });
        }
      });
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      if (scrollRafRef.current !== null) {
        cancelAnimationFrame(scrollRafRef.current);
        scrollRafRef.current = null;
      }
    };
  }, []);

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
    if (exportingRef.current || loadingIndex) return;
    try {
      const picked = await open({
        title: "Sixtar Gate: STARTRAIL 게임 폴더 선택",
        directory: true,
        multiple: false,
      });
      if (typeof picked === "string" && picked.trim()) {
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
      if (typeof picked === "string" && picked.trim()) {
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
    if (!activeChart || !selectedSong || savingRef.current || savingBms || loadingDetail) return;
    savingRef.current = true;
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
      savingRef.current = false;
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
    if (exportingRef.current || exporting || loadingIndex) return;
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
    if (!outputDir.trim()) {
      setActiveTab("extract");
      setStatusNote("저장 폴더 경로를 입력하세요.");
      return;
    }
    if (formats.length === 0 && !includeCover && !includeBms && !includeInfo) {
      setActiveTab("extract");
      setStatusNote("추출할 항목을 하나 이상 선택하세요.");
      return;
    }
    exportingRef.current = true;
    setExporting(true);
    setExportProgress({ completed: 0, total: ids.length, succeeded: 0, failed: 0 });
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
      exportingRef.current = false;
      setExporting(false);
      setExportProgress(null);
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
            disabled={loadingIndex || exporting}
          >
            <FolderOpen size={14} />
            폴더
          </button>
          <button
            className="btn"
            onClick={() => void runIndex()}
            disabled={loadingIndex || exporting}
          >
            <RefreshCw size={14} className={loadingIndex ? "spin" : ""} />
            스캔
          </button>
        </div>

        <button
          className="btn btn-primary"
          onClick={() => void handleExtract()}
          disabled={exporting || loadingIndex || (!selectedId && checkedIds.size === 0)}
        >
          <Download size={14} />
          {exporting
            ? exportProgress
              ? `추출 중 (${exportProgress.completed}/${exportProgress.total})`
              : "추출 중..."
            : extractLabel}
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
                onKeyDown={(e) => {
                  if (e.key === "Escape" && query) {
                    e.preventDefault();
                    setQuery("");
                  }
                }}
                placeholder="제목, 작곡가, 곡 ID, 차트명 검색..."
              />
              {query && (
                <button
                  type="button"
                  className="search-clear"
                  onClick={() => setQuery("")}
                  aria-label="검색어 지우기"
                  title="검색어 지우기 (Esc)"
                >
                  <X size={13} />
                </button>
              )}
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

          <div className="song-list" role="listbox" aria-label="곡 목록" ref={songListRef}>
            {filteredSongs.map((s) => (
              <SongRow
                key={s.id}
                id={s.id}
                row={s.row}
                selected={selectedId === s.id}
                checked={checkedIds.has(s.id)}
                onSelectId={handleSelectSong}
                onCheckId={toggleCheck}
              />
            ))}
          </div>
        </section>

        <section className="right-pane">
          {selectedSong && (
            <div className="detail-header">
              <div className="cover-box">
                {activeDetail?.coverDataUrl ? (
                  <img src={activeDetail.coverDataUrl} alt={selectedSong.title} />
                ) : (
                  <span>NO COVER</span>
                )}
              </div>
              <div style={{ flex: 1, minWidth: 0 }}>
                <div style={{ fontSize: 16, fontWeight: 700 }}>
                  {fullTitle(selectedSong.row)}
                </div>
                <div style={{ color: "#8b9bb4", marginTop: 4, fontSize: 12 }}>
                  차트 {selectedSong.charts.length}개 · 커버(16:9){" "}
                  {selectedSong.hasCover ? "O" : "X"} · 음원(.bank){" "}
                  {selectedSong.hasAudio ? "O" : "X"}
                </div>
                <div style={{ color: "#8b9bb4", marginTop: 3, fontSize: 11 }}>
                  프로필: <code>#BMSEDITER_PROFILE startrail</code> · Lyrebird
                  복호화 + Mikazuki 파서
                  {activeDetail ? ` · 로드 ${activeDetail.loadMs} ms` : ""}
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
                변환된 BMS ({activeDetail?.charts.length ?? 0})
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
                  disabled={exporting || savingBms || loadingDetail}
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
                {!loadingDetail && activeDetail && activeDetail.chartErrors.length > 0 && (
                  <div className="notice-box notice-error">
                    {activeDetail.chartErrors.length}개 차트를 읽지 못했습니다:
                    {activeDetail.chartErrors.map((err) => `\n· ${err}`).join("")}
                  </div>
                )}
                {!loadingDetail && activeDetail && activeDetail.charts.length === 0 && (
                  <div style={{ color: "#8b9bb4", padding: 20 }}>
                    표시할 채보 데이터가 없습니다.
                  </div>
                )}
                {!loadingDetail && activeChart && activeDetail && (
                  <>
                    <div className="diff-bar">
                      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                        {activeDetail.charts.map((c, idx) => (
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
                        채널:{" "}
                        {["16", "11", "12", "13", "14", "15", "18"]
                          .map(
                            (ch) =>
                              `Ch${ch}(${activeChart.channelCounts[ch] ?? 0})`,
                          )
                          .join(" / ")}
                      </span>
                    </div>

                    {activeChart.bmsWarnings.length > 0 && (
                      <div className="notice-box">
                        {activeChart.bmsWarnings.join("\n")}
                      </div>
                    )}

                    <pre className="bms-viewer">{deferredBmsText}</pre>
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
                {!loadingDetail && activeDetail && activeDetail.chartErrors.length > 0 && (
                  <div className="notice-box notice-error">
                    {activeDetail.chartErrors.length}개 차트를 읽지 못했습니다:
                    {activeDetail.chartErrors.map((err) => `\n· ${err}`).join("")}
                  </div>
                )}
                {!loadingDetail && activeDetail && activeDetail.charts.length === 0 && (
                  <div style={{ color: "#8b9bb4", padding: 20 }}>
                    표시할 복호화 원문이 없습니다.
                  </div>
                )}
                {!loadingDetail && activeChart && (
                  <pre className="bms-viewer">{deferredRawText}</pre>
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
                      {lastExportLog}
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
