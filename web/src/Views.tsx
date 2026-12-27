import { memo, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import {
  api,
  apiText,
  carvedRawUrl,
  type CarvedFile,
  type CarvedInfo,
  type CarvedResult,
  type CaseState,
  type DeletedFile,
  type DeletedFilesResult,
  type DeletedFinding,
  type EmailScan,
  type EncryptedFinding,
  type FlagFinding,
  type GrepHit,
  type GrepResult,
  type GrepSource,
  type MismatchFinding,
  type NameFinding,
  type Node,
  type Note,
  type Overview,
  type RawSlice,
  type Source,
  type Tag,
  type TimelineCluster,
  type TimelineEvent,
  type TriageReport,
  type WebScan,
} from "./api";
import {
  b64ToBytes,
  FileIcon,
  FolderIcon,
  fmtSize,
  fmtTime,
  fmtTimeFull,
  HexDump,
  KIND_DIR,
  type MenuItem,
  type OpenMenu,
  u,
} from "./util";
import { Dropdown } from "./Dropdown";
import { useListNav, VirtualTable } from "./virtual";

const rowProps = (fn: () => void) => ({
  tabIndex: 0,
  onClick: (e: ReactMouseEvent<HTMLElement>) => {
    fn();
    // A mouse click must not leave a keyboard focus ring on the row. After
    // the selection moves from the keyboard (e.g. PageUp in Timeline), the
    // old clicked row would otherwise keep a focus outline.
    e.currentTarget.blur();
  },
  onKeyDown: (e: React.KeyboardEvent) => {
    // The list keyboard handler already opened the cursor row.
    if (e.defaultPrevented) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      fn();
      (e.currentTarget as HTMLElement).blur();
    }
  },
});

function seeInMainItem(node: Node | null, seeInMain: (n: Node) => void, disabledReason?: string): MenuItem {
  if (!node) {
    return { label: "See in Main", disabled: true, title: disabledReason ?? "No file is linked to this item" };
  }
  return {
    label: "See in Main",
    disabled: !!disabledReason,
    title: disabledReason,
    onClick: () => seeInMain(node),
  };
}

function downloadItem(node: Node | null, onDownload: (n: Node) => void, disabledReason?: string): MenuItem {
  if (!node) {
    return { label: "Download file", disabled: true, title: disabledReason ?? "No file is linked to this item" };
  }
  return {
    label: node.kind === KIND_DIR ? "Download folder" : "Download file",
    onClick: () => onDownload(node),
  };
}

// A row is highlighted only when it is the file currently shown in the
// preview. Matching by node id (falling back to volume + path) keeps every
// tab in sync without a second keyboard-cursor highlight layer.
function matchesSelected(
  selected: { node: Node; volumeId: number } | null,
  volumeId: number | undefined,
  nodeId: number | undefined,
  path: string | undefined | null
): boolean {
  if (!selected) return false;
  if (volumeId != null && selected.volumeId !== volumeId) return false;
  if (nodeId != null && nodeId > 0 && selected.node.id > 0) {
    return selected.node.id === nodeId;
  }
  return !!path && selected.node.path === path;
}

// ---------------- Search ----------------

export const SearchView = memo(function SearchView({
  results,
  mode,
  onOpen,
  seeInMain,
  openMenu,
  selected,
  onDownload,
}: {
  results: Node[] | null;
  mode: "file" | "content" | "all";
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  selected: { node: Node; volumeId: number } | null;
  onDownload: (n: Node) => void;
}) {
  if (results === null) return <div className="muted pad">Searching…</div>;
  if (results.length === 0)
    return (
      <div className="muted pad">
        {mode === "content" ? "No matching file contents." : "No matching names or paths."}
      </div>
    );
  return (
    <VirtualTable
      count={results.length}
      colSpan={3}
      rowHeight={53}
      className="search-tbl"
      wrapProps={{ "data-scope": "search", onContextMenu: (e) => openMenu(e) }}
      beforeTable={<div className="result-head">{results.length} results</div>}
      colgroup={
        <colgroup>
          <col />
          <col className="col-size" />
          <col className="col-src" />
        </colgroup>
      }
      head={
        <tr>
          <th>Path</th>
          <th className="num">Size</th>
          <th>Source</th>
        </tr>
      }
      renderRow={(i) => {
        const n = results[i];
        return (
          <tr
            key={`${n.source_id}-${n.volume_id}-${n.id}-${n.path}`}
            className={
              "row" +
              (n.deleted ? " deleted" : "") +
              (matchesSelected(selected, n.volume_id, n.id, n.path) ? " selected" : "")
            }
            {...rowProps(() => onOpen(n))}
            onContextMenu={(e) =>
              openMenu(e, {
                copyPath: n.path,
                extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
              })
            }
          >
            <td className="namecell">
              <div className="name-line">
                {n.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
                <span className="path-text" title={n.path}>{n.path}</span>
                {n.deleted && <span className="tag-del">deleted</span>}
              </div>
              {n.snippet && <div className="snippet">{n.snippet}</div>}
            </td>
            <td className="num">{n.kind === KIND_DIR ? "—" : fmtSize(n.size)}</td>
            <td className="mono">#{n.source_id}</td>
          </tr>
        );
      }}
    />
  );
});

// ---------------- Timeline ----------------

function fmtBucketSecs(secs: number): string {
  if (!secs || secs <= 0) return "—";
  if (secs % 86400 === 0) return `${secs / 86400}d`;
  if (secs % 3600 === 0) return `${secs / 3600}h`;
  return `${Math.round(secs / 60)}m`;
}

function toLocalInput(sec: number): string {
  const d = new Date(sec * 1000);
  const p = (x: number) => String(x).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

function fromLocalInput(v: string): number | null {
  if (!v) return null;
  const t = new Date(v).getTime();
  if (!Number.isFinite(t)) return null;
  return Math.floor(t / 1000);
}

function timeTicks(lo: number, hi: number): { t: number; label: string }[] {
  const out: { t: number; label: string }[] = [];
  const span = Math.max(1, hi - lo);
  const p = (x: number) => String(x).padStart(2, "0");
  const start = new Date(lo * 1000);
  const end = new Date(hi * 1000);
  if (span > 3 * 365 * 86400) {
    for (let y = start.getFullYear(); y <= end.getFullYear(); y++) {
      const t = Math.floor(new Date(y, 0, 1).getTime() / 1000);
      if (t >= lo && t <= hi) out.push({ t, label: String(y) });
    }
    if (out.length === 0) out.push({ t: lo, label: String(start.getFullYear()) });
    return out;
  }
  if (span > 120 * 86400) {
    const stepM = span > 2 * 365 * 86400 ? 3 : 1;
    const d = new Date(start.getFullYear(), start.getMonth(), 1);
    for (let guard = 0; guard < 600 && d.getTime() / 1000 <= hi; guard++) {
      const t = Math.floor(d.getTime() / 1000);
      if (t >= lo) out.push({ t, label: `${String(d.getFullYear()).slice(2)}-${p(d.getMonth() + 1)}` });
      d.setMonth(d.getMonth() + stepM);
    }
    return out;
  }
  if (span > 2 * 86400) {
    const days = Math.ceil(span / 86400);
    const stepD = Math.max(1, Math.ceil(days / 12));
    const d = new Date(start.getFullYear(), start.getMonth(), start.getDate());
    for (let guard = 0; guard < 600 && d.getTime() / 1000 <= hi; guard++) {
      const t = Math.floor(d.getTime() / 1000);
      if (t >= lo) out.push({ t, label: `${p(d.getMonth() + 1)}-${p(d.getDate())}` });
      d.setDate(d.getDate() + stepD);
    }
    return out;
  }
  const hours = Math.ceil(span / 3600);
  const stepH = Math.max(1, Math.ceil(hours / 12));
  const d = new Date(lo * 1000);
  d.setMinutes(0, 0, 0);
  for (let guard = 0; guard < 600 && d.getTime() / 1000 <= hi; guard++) {
    const t = Math.floor(d.getTime() / 1000);
    if (t >= lo) out.push({ t, label: `${p(d.getHours())}:00` });
    d.setHours(d.getHours() + stepH);
  }
  if (out.length === 0) out.push({ t: lo, label: `${p(start.getHours())}:${p(start.getMinutes())}` });
  return out;
}

// Vivid (non-red) lane colors so each top-level folder is easy to tell
// apart. Deleted stays red (--chart-del).
const LANE_COLORS = [
  "#0ea5e9",
  "#f59e0b",
  "#8b5cf6",
  "#10b981",
  "#3b82f6",
  "#f97316",
  "#a855f7",
  "#06b6d4",
  "#84cc16",
  "#14b8a6",
  "#6366f1",
  "#eab308",
];

function ClusterChart({
  data,
  onDrill,
}: {
  data: TimelineCluster;
  onDrill: (from: number, to: number) => void;
}) {
  const lanes = data.lanes ?? [];
  const lo = data.min ?? 0;
  const hi = data.max ?? lo + 1;
  const span = Math.max(1, hi - lo);
  const [tip, setTip] = useState<{ lane: number; cell: number; x: number; y: number } | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ w: 0, h: 0 });

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => setBox({ w: el.clientWidth, h: el.clientHeight });
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    window.addEventListener("resize", update);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [lanes.length > 0]);

  const labelW = u(220);
  const plotL = u(18);
  const plotR = u(24);
  const axisH = u(40);
  const bucket = data.lane_bucket_secs || 86400;
  const columns = Math.max(1, Math.floor((hi - lo) / bucket) + 1);
  const laneH =
    lanes.length > 0
      ? Math.max(u(30), Math.min(u(46), Math.floor(((box.h || u(420)) - axisH) / lanes.length)))
      : u(30);
  const barH = Math.max(u(12), laneH - u(10));
  const availPlot = Math.max(u(320), (box.w || u(900)) - labelW - u(2) - plotL - plotR);
  const plotW = Math.max(availPlot, columns * u(28) + u(4));
  const width = plotL + plotW + plotR;
  const height = lanes.length * laneH + axisH;
  const xOf = (t: number) => plotL + ((t - lo) / span) * plotW;
  const rawTicks = timeTicks(lo, hi);
  const maxTicks = Math.max(3, Math.floor(plotW / u(84)));
  const tickStep = Math.max(1, Math.ceil(rawTicks.length / maxTicks));
  const ticks = rawTicks.filter((_, i) => i % tickStep === 0);

  return (
    <div className="cluster-chart-wrap">
      <div className="cluster-actions">
        <div className="tl-legend small">
          <span className="tl-legend-multi" aria-hidden="true">
            {LANE_COLORS.slice(0, 6).map((c) => (
              <i key={c} style={{ background: c }} />
            ))}
          </span>
          <span>allocated (color per folder)</span>
          <span><i className="tl-swatch del" /> deleted</span>
        </div>
        <div className="spacer" />
        <span className="muted small">
          Click a block to drill to List · each lane is a top-level folder · scroll horizontally when the range is long
        </span>
      </div>
      {lanes.length === 0 ? (
        <div className="muted pad">No dated files to cluster.</div>
      ) : (
        <div className="cluster-lane-scroll" ref={scrollRef}>
          <div className="cluster-lane-grid" style={{ width: labelW + width }}>
            <div className="cluster-lane-labels" style={{ width: labelW }}>
              {lanes.map((l, li) => {
                const laneColor = LANE_COLORS[li % LANE_COLORS.length];
                return (
                  <div
                    key={l.key}
                    className={"cluster-lane-label" + (tip?.lane === li ? " active" : "")}
                    style={{ height: laneH, borderLeftColor: laneColor }}
                    title={`${l.label} · ${l.total.toLocaleString()} files`}
                  >
                    <span className="cl-lane-dot" style={{ background: laneColor }} aria-hidden="true" />
                    <span className="cl-lane-name">{l.label}</span>
                    <span className="cl-lane-count">({l.total.toLocaleString()})</span>
                  </div>
                );
              })}
              <div className="cluster-lane-axis-spacer" style={{ height: axisH }} />
            </div>
            <svg
              className="cluster-lane-svg"
              width={width}
              height={height}
              viewBox={`0 0 ${width} ${height}`}
              role="img"
              aria-label="Timeline event cluster lanes"
              onMouseLeave={() => setTip(null)}
            >
              {lanes.map((_, li) => (
                <rect
                  key={`bg-${li}`}
                  className={"cl-lane-bg" + (li % 2 ? " alt" : "")}
                  x={0}
                  y={li * laneH}
                  width={width}
                  height={laneH}
                />
              ))}
              {lanes.map((_, li) => (
                <line
                  key={`sep-${li}`}
                  className="cl-lane-sep"
                  x1={0}
                  y1={(li + 1) * laneH}
                  x2={width}
                  y2={(li + 1) * laneH}
                />
              ))}
              {ticks.map((tk) => {
                const x = xOf(tk.t);
                return (
                  <g key={`tick-${tk.t}`}>
                    <line className="cl-grid-line" x1={x} y1={0} x2={x} y2={lanes.length * laneH} />
                    <text className="cl-axis-label" x={x} y={lanes.length * laneH + 18} textAnchor="middle">
                      {tk.label}
                    </text>
                  </g>
                );
              })}
              {lanes.map((l, li) => {
                const laneColor = LANE_COLORS[li % LANE_COLORS.length];
                return (
                  <g key={`lane-${l.key}`}>
                    {l.cells.map((c, ci) => {
                      const x1 = xOf(c.start);
                      const x2 = xOf(Math.min(c.end, hi));
                      const w = Math.max(2, x2 - x1 - 1);
                      const y = li * laneH + (laneH - barH) / 2;
                      const delW = c.total > 0 ? w * (c.deleted / c.total) : 0;
                      const allocW = Math.max(0, w - delW);
                      const active = tip?.lane === li && tip?.cell === ci;
                      return (
                        <g
                          key={`cell-${c.start}`}
                          className="cl-cell-g"
                          onMouseMove={(e) => setTip({ lane: li, cell: ci, x: e.clientX, y: e.clientY })}
                          onMouseEnter={(e) => setTip({ lane: li, cell: ci, x: e.clientX, y: e.clientY })}
                          onClick={() => {
                            setTip(null);
                            onDrill(c.start, c.end);
                          }}
                        >
                          <rect x={x1} y={li * laneH} width={w} height={laneH} fill="transparent" />
                          {allocW > 0 && (
                            <rect
                              className={"cl-cell alloc" + (active ? " active" : "")}
                              x={x1}
                              y={y}
                              width={allocW}
                              height={barH}
                              rx={2}
                              style={{ fill: laneColor }}
                            />
                          )}
                          {delW > 0 && (
                            <rect
                              className={"cl-cell del" + (active ? " active" : "")}
                              x={x1 + allocW}
                              y={y}
                              width={Math.max(1, delW)}
                              height={barH}
                              rx={2}
                            />
                          )}
                        </g>
                      );
                    })}
                  </g>
                );
              })}
              <line
                className="cl-axis"
                x1={plotL}
                y1={lanes.length * laneH}
                x2={width - plotR}
                y2={lanes.length * laneH}
              />
            </svg>
          </div>
        </div>
      )}
      {tip && lanes[tip.lane]?.cells[tip.cell] && (
        <div className="cluster-tip" style={{ left: tip.x + u(14), top: tip.y + u(14) }}>
          <div className="mono"><b>{lanes[tip.lane].label}</b></div>
          <div className="mono">
            {fmtTime(lanes[tip.lane].cells[tip.cell].start)} → {fmtTime(lanes[tip.lane].cells[tip.cell].end)}
          </div>
          <div>
            <b>{lanes[tip.lane].cells[tip.cell].total.toLocaleString()}</b> files ·{" "}
            {lanes[tip.lane].cells[tip.cell].allocated.toLocaleString()} allocated ·{" "}
            {lanes[tip.lane].cells[tip.cell].deleted.toLocaleString()} deleted
          </div>
          <div className="muted small">Click to drill to List</div>
        </div>
      )}
    </div>
  );
}


function timelineToNode(ev: TimelineEvent): Node {
  return {
    id: ev.node_id,
    inode: ev.inode,
    name: ev.name,
    path: ev.path,
    kind: ev.kind,
    size: ev.size,
    mode: ev.mode,
    uid: ev.uid,
    gid: ev.gid,
    atime: ev.atime,
    mtime: ev.mtime,
    ctime: ev.ctime,
    crtime: ev.crtime,
    deleted: ev.deleted,
    volume_id: ev.volume_id,
    source_id: ev.source_id,
  };
}

// M15.2: Timeline List is virtualized and keeps its own keyboard cursor.
// Arrow keys move the cursor (and follow with the preview); Enter opens it.
function TimelineList({
  events,
  onOpen,
  seeInMain,
  openMenu,
  onDownload,
  kbdActive,
  autoOpen,
  selected,
}: {
  events: TimelineEvent[];
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  onDownload: (n: Node) => void;
  kbdActive: boolean;
  autoOpen: boolean;
  selected: { node: Node; volumeId: number } | null;
}) {
  const scrollRef = useRef<((i: number) => void) | null>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const selectedIndex = useMemo(() => {
    if (!selected) return -1;
    return events.findIndex((ev) =>
      matchesSelected(selected, ev.volume_id, ev.node_id, ev.path)
    );
  }, [events, selected]);
  const { cursor, setCursor } = useListNav(kbdActive, events.length, {
    onActivate: (i) => {
      const ev = events[i];
      if (ev) onOpen(timelineToNode(ev));
    },
    scrollTo: (i) => scrollRef.current?.(i),
    selectedIndex,
    selectedItemMatches: (i) => {
      const ev = events[i];
      return !!ev && matchesSelected(selected, ev.volume_id, ev.node_id, ev.path);
    },
    resetKey: "timeline",
    autoOpen,
    onPageScroll: (dir) => {
      const el = wrapRef.current;
      if (!el) return;
      const page = Math.max(120, el.clientHeight - 34);
      el.scrollTop = Math.max(
        0,
        Math.min(el.scrollHeight - el.clientHeight, el.scrollTop + dir * page)
      );
    },
  });
  return (
    <VirtualTable
      count={events.length}
      colSpan={4}
      rowHeight={34}
      className="timeline-tbl"
      cursor={cursor}
      scrollerRef={wrapRef}
      attachScrollerRef
      registerScrollRef={scrollRef}
      wrapProps={{ "data-scope": "timeline", onContextMenu: (e) => openMenu(e) }}
      beforeTable={<div className="result-head">{events.length} events (newest modified first)</div>}
      colgroup={
        <colgroup>
          <col className="col-time" />
          <col />
          <col className="col-size" />
          <col className="col-src" />
        </colgroup>
      }
      head={
        <tr>
          <th>Time</th>
          <th>Name / Path</th>
          <th className="num">Size</th>
          <th>Source</th>
        </tr>
      }
      renderRow={(i, kbd) => {
        const ev = events[i];
        const n = timelineToNode(ev);
        return (
          <tr
            key={`${ev.volume_id}-${ev.node_id}`}
            className={
              "row" +
              (ev.deleted ? " deleted" : "") +
              (kbd ? " kbd-sel" : "")
            }
            {...rowProps(() => {
              setCursor(i);
              onOpen(n);
            })}
            onContextMenu={(e) =>
              openMenu(e, {
                copyName: ev.name,
                copyPath: ev.path,
                extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
              })
            }
          >
            <td className="mono nowrap tl-time" title={fmtTimeFull(ev.mtime)}>{fmtTime(ev.mtime)}</td>
            <td className="namecell">
              <div className="name-line">
                {ev.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
                <span className="path-text" title={ev.path}>
                  {ev.path}
                </span>
                {ev.deleted && <span className="tag-del">deleted</span>}
              </div>
            </td>
            <td className="num">{ev.kind === KIND_DIR ? "—" : fmtSize(ev.size)}</td>
            <td className="mono">#{ev.source_id}</td>
          </tr>
        );
      }}
    />
  );
}

export const TimelineView = memo(function TimelineView({
  events,
  mode,
  onModeChange,
  cluster,
  clusterLoading,
  clusterErr,
  range,
  onDrill,
  onRangeChange,
  onClearRange,
  onOpen,
  seeInMain,
  openMenu,
  onDownload,
  kbdActive,
  autoOpen,
  selected,
}: {
  events: TimelineEvent[] | null;
  mode: "list" | "cluster";
  onModeChange: (m: "list" | "cluster") => void;
  cluster: TimelineCluster | null;
  clusterLoading: boolean;
  clusterErr: string | null;
  range: { from: number; to: number } | null;
  onDrill: (from: number, to: number) => void;
  onRangeChange: (from: number, to: number) => void;
  onClearRange: () => void;
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  onDownload: (n: Node) => void;
  kbdActive: boolean;
  autoOpen: boolean;
  selected: { node: Node; volumeId: number } | null;
}) {
  const [fromInput, setFromInput] = useState(range ? toLocalInput(range.from) : "");
  const [toInput, setToInput] = useState(range ? toLocalInput(range.to) : "");
  useEffect(() => {
    setFromInput(range ? toLocalInput(range.from) : "");
    setToInput(range ? toLocalInput(range.to) : "");
  }, [range?.from, range?.to]);
  const applyFrom = fromLocalInput(fromInput);
  const applyTo = fromLocalInput(toInput);
  const rangeValid = applyFrom != null && applyTo != null && applyFrom <= applyTo;
  const applyRange = () => {
    if (applyFrom == null || applyTo == null || applyFrom > applyTo) return;
    onRangeChange(applyFrom, applyTo);
  };
  return (
    <div className="timeline-wrap">
      <div className="triage-toolbar timeline-toolbar">
        <div className="subtabs" role="tablist" aria-label="Timeline views">
          <button
            className={"subtab" + (mode === "list" ? " active" : "")}
            onClick={() => onModeChange("list")}
            aria-pressed={mode === "list"}
          >
            List
          </button>
          <button
            className={"subtab" + (mode === "cluster" ? " active" : "")}
            onClick={() => onModeChange("cluster")}
            aria-pressed={mode === "cluster"}
          >
            Cluster
          </button>
        </div>
        <div className="spacer" />
        {mode === "list" && (
          <div className="tl-range">
            <label className="tl-range-field">
              <span className="muted small">From</span>
              <input
                className="input tl-date"
                type="datetime-local"
                step={1}
                value={fromInput}
                onChange={(e) => setFromInput(e.target.value)}
                aria-label="Timeline range from"
              />
            </label>
            <label className="tl-range-field">
              <span className="muted small">To</span>
              <input
                className="input tl-date"
                type="datetime-local"
                step={1}
                value={toInput}
                onChange={(e) => setToInput(e.target.value)}
                aria-label="Timeline range to"
              />
            </label>
            <button
              className="btn small btn-primary"
              onClick={applyRange}
              disabled={!rangeValid}
              title={rangeValid ? "Filter the list to this time range" : "Enter From and To, with From before To"}
            >
              Apply range
            </button>
            {range && (
              <>
                <span className="range-chip" title="Timeline is filtered by a time range">
                  Range: <b className="mono">{fmtTime(range.from)} → {fmtTime(range.to)}</b>
                </span>
                <button className="btn small" onClick={onClearRange}>
                  Clear filter
                </button>
              </>
            )}
          </div>
        )}
        {mode === "cluster" && (
          <span className="muted small">Event Cluster · one lane per top-level folder over time</span>
        )}
      </div>

      {mode === "cluster" ? (
        <div className="cluster-wrap" data-scope="timeline-cluster" onContextMenu={(e) => openMenu(e)}>
          {clusterErr && <div className="muted pad err">{clusterErr}</div>}
          {clusterLoading && !cluster && <div className="muted pad">Loading timeline cluster…</div>}
          {!clusterLoading && !clusterErr && cluster && (cluster.lanes?.length ?? 0) === 0 && (
            <div className="muted pad">No dated files to cluster.</div>
          )}
          {cluster && (cluster.lanes?.length ?? 0) > 0 && (
            <>
              <div className="cluster-meta muted small">
                {cluster.dated_files.toLocaleString()} dated files · {cluster.lanes.length} cluster
                {cluster.lanes.length === 1 ? "" : "s"} · time cell {fmtBucketSecs(cluster.lane_bucket_secs)}
                {cluster.min && cluster.max ? ` · ${fmtTime(cluster.min)} → ${fmtTime(cluster.max)}` : ""}
                {cluster.notes.map((n, i) => (
                  <div key={i} className="note">{n}</div>
                ))}
              </div>
              <ClusterChart data={cluster} onDrill={onDrill} />
            </>
          )}
        </div>
      ) : events === null ? (
        <div className="muted pad">Loading timeline…</div>
      ) : events.length === 0 ? (
        <div className="muted pad">
          {range
            ? "No files in this time range."
            : "No files with a modified time (or all are deleted/outside the range)."}
        </div>
      ) : (
        <TimelineList
          events={events}
          onOpen={onOpen}
          seeInMain={seeInMain}
          openMenu={openMenu}
          onDownload={onDownload}
          kbdActive={kbdActive && mode === "list"}
          autoOpen={autoOpen}
          selected={selected}
        />
      )}
    </div>
  );
});

// ---------------- Tags ----------------

function tagToNode(t: Tag): Node {
  return {
    id: t.node_id,
    inode: 0,
    name: t.name ?? t.path?.split("/").pop() ?? "",
    path: t.path ?? "/",
    kind: 1,
    size: 0,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: 0,
    deleted: !!t.deleted,
    volume_id: t.volume_id,
    source_id: t.source_id,
  };
}

function TagsView({
  tags,
  onActivate,
  seeInMain,
  openMenu,
  cursor,
  onDownload,
  onRemoveTag,
}: {
  tags: Tag[] | null;
  onActivate: (i: number) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  cursor?: number | null;
  onDownload: (n: Node) => void;
  onRemoveTag: (tagId: number) => void;
}) {
  if (tags === null) return <div className="muted pad">Loading tags…</div>;
  if (tags.length === 0) return <div className="muted pad">No tags yet. Add one from the file preview panel.</div>;
  return (
    <div
      className="tablewrap"
      data-scope="tags"
      onContextMenu={(e) => openMenu(e)}
    >
      <div className="result-head">{tags.length} tags</div>
      <table className="tbl">
        <colgroup>
          <col className="col-tag" />
          <col />
          <col className="col-src" />
        </colgroup>
        <thead>
          <tr>
            <th>Label</th>
            <th>Path</th>
            <th>Source</th>
          </tr>
        </thead>
        <tbody>
          {tags.map((t, i) => {
            const n = tagToNode(t);
            return (
              <tr
                key={t.id}
                id={`ann-nav-${i}`}
                className={"row" + (t.deleted ? " deleted" : "") + (cursor === i ? " kbd-sel" : "")}
                {...rowProps(() => onActivate(i))}
                onContextMenu={(e) =>
                  openMenu(e, {
                    copyText: t.label,
                    copyPath: t.path ?? undefined,
                    extra: [
                      downloadItem(n, onDownload),
                      seeInMainItem(n, seeInMain),
                      {
                        label: "Delete tag",
                        onClick: () => {
                          if (window.confirm("Delete this tag?")) onRemoveTag(t.id);
                        },
                      },
                    ],
                  })
                }
              >
                <td>
                  <span className="chip">{t.label}</span>
                </td>
                <td className="namecell">
                  <div className="name-line">
                    <FileIcon />
                    <span className="path-text" title={t.path}>{t.path}</span>
                    {t.deleted && <span className="tag-del">deleted</span>}
                  </div>
                </td>
                <td className="mono">#{t.source_id}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

// ---------------- Annotations: tags + notes (M9) ----------------

function noteToNode(nt: Note): Node {
  return {
    id: nt.node_id,
    inode: 0,
    name: nt.name ?? nt.path?.split("/").pop() ?? "",
    path: nt.path ?? "/",
    kind: 1,
    size: 0,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: 0,
    deleted: !!nt.deleted,
    volume_id: nt.volume_id ?? 0,
    source_id: nt.source_id,
  };
}

export const AnnotationsView = memo(function AnnotationsView({
  tags,
  notes,
  notesLoading,
  notesError,
  notesQuery,
  setNotesQuery,
  tab,
  onTabChange,
  onOpen,
  seeInMain,
  openMenu,
  caseNote,
  caseNoteDraft,
  caseNoteBusy,
  onCaseNoteDraft,
  onSaveCaseNote,
  onDeleteNote,
  onDownload,
  onRemoveTag,
  selected,
  kbdActive,
  autoOpen,
}: {
  tags: Tag[] | null;
  notes: Note[] | null;
  notesLoading: boolean;
  notesError: string | null;
  notesQuery: string;
  setNotesQuery: (v: string) => void;
  tab: "tags" | "notes";
  onTabChange: (t: "tags" | "notes") => void;
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  caseNote: string;
  caseNoteDraft: string;
  caseNoteBusy: boolean;
  onCaseNoteDraft: (v: string) => void;
  onSaveCaseNote: () => void;
  onDeleteNote: (id: number) => void;
  onDownload: (n: Node) => void;
  onRemoveTag: (tagId: number) => void;
  selected: { node: Node; volumeId: number } | null;
  kbdActive: boolean;
  autoOpen: boolean;
}) {
  const navCount = tab === "tags" ? (tags?.length ?? 0) : (notes?.length ?? 0);
  const tagSelectedIndex = tags
    ? tags.findIndex((t) => matchesSelected(selected, t.volume_id, t.node_id, t.path))
    : -1;
  const noteSelectedIndex = notes
    ? notes.findIndex((nt) => matchesSelected(selected, nt.volume_id, nt.node_id, nt.path))
    : -1;
  const selectedIndex = tab === "tags" ? tagSelectedIndex : noteSelectedIndex;
  const openAt = (i: number) => {
    if (tab === "tags") {
      const t = tags?.[i];
      if (t) onOpen(tagToNode(t));
    } else {
      const nt = notes?.[i];
      if (nt) onOpen(noteToNode(nt));
    }
  };
  const { cursor, setCursor } = useListNav(kbdActive, navCount, {
    onActivate: openAt,
    scrollTo: (i) => document.getElementById(`ann-nav-${i}`)?.scrollIntoView({ block: "nearest" }),
    selectedIndex,
    selectedItemMatches: (i) => {
      if (tab === "tags") {
        const t = tags?.[i];
        return !!t && matchesSelected(selected, t.volume_id, t.node_id, t.path);
      }
      const nt = notes?.[i];
      return !!nt && matchesSelected(selected, nt.volume_id, nt.node_id, nt.path);
    },
    resetKey: tab,
    autoOpen,
  });
  const openIndex = (i: number) => {
    setCursor(i);
    openAt(i);
  };
  return (
    <div className="annotations-wrap">
      <div className="triage-toolbar annotations-toolbar">
        <div className="subtabs" role="tablist" aria-label="Annotation categories">
          <button
            className={"subtab" + (tab === "tags" ? " active" : "")}
            onClick={() => onTabChange("tags")}
            aria-pressed={tab === "tags"}
          >
            Tags <span className="count">{tags ? tags.length : "…"}</span>
          </button>
          <button
            className={"subtab" + (tab === "notes" ? " active" : "")}
            onClick={() => onTabChange("notes")}
            aria-pressed={tab === "notes"}
          >
            Notes <span className="count">{notes ? notes.length : "…"}</span>
          </button>
        </div>
        <div className="spacer" />
        {tab === "notes" && (
          <input
            className="input ann-search"
            placeholder="Search notes…"
            aria-label="Search analyst notes"
            value={notesQuery}
            onChange={(e) => setNotesQuery(e.target.value)}
          />
        )}
      </div>

      {tab === "tags" ? (
        <TagsView
          tags={tags}
          onActivate={openIndex}
          seeInMain={seeInMain}
          openMenu={openMenu}
          cursor={cursor}
          onDownload={onDownload}
          onRemoveTag={onRemoveTag}
        />
      ) : (
        <div className="ann-notes">
          <section className="ann-case-note">
            <div className="ann-case-head">
              <h3>Case note</h3>
              {caseNoteBusy && <span className="muted small">Saving…</span>}
            </div>
            <textarea
              className="input ann-case-input"
              rows={3}
              placeholder="General note for this case…"
              aria-label="Case note"
              value={caseNoteDraft}
              onChange={(e) => onCaseNoteDraft(e.target.value)}
            />
            <div className="ann-case-actions">
              <button
                className="btn small"
                onClick={onSaveCaseNote}
                disabled={caseNoteBusy || caseNoteDraft === caseNote}
              >
                Save case note
              </button>
              {caseNoteDraft !== caseNote && <span className="muted small">unsaved</span>}
            </div>
          </section>

          {notesError && <div className="muted pad err">{notesError}</div>}
          {notesLoading && !notes && <div className="muted pad">Loading notes…</div>}
          {notes && notes.length === 0 && (
            <div className="muted pad">
              {notesQuery.trim()
                ? "No notes match."
                : "No analyst notes yet. Add one from the preview inspector."}
            </div>
          )}
          {notes && notes.length > 0 && (
            <div className="tablewrap" data-scope="notes" onContextMenu={(e) => openMenu(e)}>
              <div className="result-head">
                {notes.length} {notesQuery.trim() ? "matching " : ""}note{notes.length === 1 ? "" : "s"}
              </div>
              <table className="tbl notes-tbl">
                <colgroup>
                  <col className="col-time" />
                  <col />
                  <col className="col-src" />
                </colgroup>
                <thead>
                  <tr>
                    <th>Updated</th>
                    <th>File / Note</th>
                    <th>Source</th>
                  </tr>
                </thead>
                <tbody>
                  {notes.map((nt, i) => {
                    const n = noteToNode(nt);
                    return (
                      <tr
                        key={nt.id}
                        id={`ann-nav-${i}`}
                        className={"row" + (nt.deleted ? " deleted" : "") + (cursor === i ? " kbd-sel" : "")}
                        {...rowProps(() => openIndex(i))}
                        onContextMenu={(e) =>
                          openMenu(e, {
                            copyName: nt.name ?? undefined,
                            copyPath: nt.path ?? undefined,
                            extra: [
                              downloadItem(n, onDownload),
                              seeInMainItem(n, seeInMain),
                              {
                                label: "Delete note",
                                onClick: () => {
                                  if (window.confirm("Delete this note?")) onDeleteNote(nt.id);
                                },
                              },
                            ],
                          })
                        }
                      >
                        <td className="mono nowrap">{fmtTimeFull(nt.updated_at ?? nt.created_at ?? 0)}</td>
                        <td className="note-cell">
                          <div className="name-line">
                            <FileIcon />
                            <span className="path-text" title={nt.path}>{nt.path ?? `node #${nt.node_id}`}</span>
                            {nt.deleted && <span className="tag-del">deleted</span>}
                          </div>
                          <div className="note-body" title={nt.body}>{nt.body}</div>
                        </td>
                        <td className="mono">#{nt.source_id}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </div>
      )}
    </div>
  );
});

// ---------------- Triage ----------------

export const TriageView = memo(function TriageView({
  res,
  busy,
  quick,
  setQuick,
  all,
  setAll,
  onRun,
  onOpen,
  seeInMain,
  openMenu,
  onDownload,
  kbdActive,
  autoOpen,
  selected,
}: {
  res: TriageReport | null;
  busy: boolean;
  quick: boolean;
  setQuick: (v: boolean) => void;
  all: boolean;
  setAll: (v: boolean) => void;
  onRun: () => void;
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  onDownload: (n: Node) => void;
  kbdActive: boolean;
  autoOpen: boolean;
  selected: { node: Node; volumeId: number } | null;
}) {
  const findingNode = (
    source_id: number,
    volume_id: number,
    path: string,
    node_id: number | undefined,
    deleted: boolean,
    size = 0
  ): Node => ({
    id: node_id ?? 0,
    inode: 0,
    name: path.split("/").pop() || path,
    path,
    kind: 1,
    size,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: 0,
    deleted,
    volume_id,
    source_id,
  });
  const flagNode = (f: FlagFinding): Node | null => {
    const loc = f.locations.find((l) => l.path);
    const path = f.path ?? loc?.path;
    if (!path) return null;
    return findingNode(f.source_id, f.volume_id, path, f.node_id ?? loc?.node_id, f.deleted);
  };
  const openFlag = (f: FlagFinding) => {
    const n = flagNode(f);
    if (n) onOpen(n);
  };
  const openName = (n: NameFinding) =>
    onOpen(findingNode(n.source_id, n.volume_id, n.path, n.node_id, n.deleted, n.size));
  const openMismatch = (m: MismatchFinding) =>
    onOpen(findingNode(m.source_id, m.volume_id, m.path, m.node_id, m.deleted, m.size));
  const openEncrypted = (e: EncryptedFinding) =>
    onOpen(findingNode(e.source_id, e.volume_id, e.path, e.node_id, e.deleted, e.size));
  const openDeleted = (d: DeletedFinding) =>
    onOpen(findingNode(d.source_id, d.volume_id, d.path, d.node_id, true, d.size));
  const mismatch = res?.mismatch ?? [];
  const encrypted = res?.encrypted ?? [];
  const interesting = res?.interesting ?? [];
  const allFlags = res?.flags ?? [];
  const flags = allFlags.filter((f) => (f.confidence ?? "high") === "high");
  const flagCandidates = allFlags.filter((f) => f.confidence === "candidate");
  const navActions: (() => void)[] = [];
  const navTargets: { volumeId: number; nodeId?: number; path: string }[] = [];
  const nextNav = (
    fn: (() => void) | null,
    volumeId: number,
    nodeId: number | undefined,
    path: string
  ) => {
    if (!fn) return -1;
    navActions.push(fn);
    navTargets.push({ volumeId, nodeId, path });
    return navActions.length - 1;
  };
  const flagNav = flags.map((f) => {
    const n = flagNode(f);
    return n ? nextNav(() => openFlag(f), n.volume_id ?? f.volume_id, n.id ?? undefined, n.path) : -1;
  });
  const candNav = flagCandidates.map((f) => {
    const n = flagNode(f);
    return n ? nextNav(() => openFlag(f), n.volume_id ?? f.volume_id, n.id ?? undefined, n.path) : -1;
  });
  const suspNav = (res?.suspicious ?? []).map((n) =>
    nextNav(() => openName(n), n.volume_id, n.node_id, n.path)
  );
  const mismatchNav = mismatch.map((m) =>
    nextNav(() => openMismatch(m), m.volume_id, m.node_id, m.path)
  );
  const encNav = encrypted.map((e) =>
    nextNav(() => openEncrypted(e), e.volume_id, e.node_id, e.path)
  );
  const intNav = interesting.map((n) =>
    nextNav(() => openName(n), n.volume_id, n.node_id, n.path)
  );
  const delNav = (res?.deleted ?? []).map((d) =>
    nextNav(() => openDeleted(d), d.volume_id, d.node_id, d.path)
  );
  const selectedIndex = selected
    ? navTargets.findIndex((t) => matchesSelected(selected, t.volumeId, t.nodeId, t.path))
    : -1;
  const { cursor, setCursor } = useListNav(kbdActive, navActions.length, {
    onActivate: (i) => navActions[i]?.(),
    scrollTo: (i) => document.getElementById(`triage-nav-${i}`)?.scrollIntoView({ block: "nearest" }),
    selectedIndex,
    selectedItemMatches: (i) => {
      const t = navTargets[i];
      return !!t && matchesSelected(selected, t.volumeId, t.nodeId, t.path);
    },
    resetKey: "triage",
    autoOpen,
  });
  const clickNav = (i: number, fn: () => void) => {
    setCursor(i);
    fn();
  };
  const renderFlagRow = (f: FlagFinding, i: number, candidate = false, navIdx = -1) => {
    const n = flagNode(f);
    return (
      <div
        key={`${f.value}-${i}`}
        id={navIdx >= 0 ? `triage-nav-${navIdx}` : undefined}
        className={
          "triage-row" +
          (n ? " clickable" : "") +
          (navIdx >= 0 && cursor === navIdx ? " kbd-sel" : "")
        }
        {...(n ? rowProps(() => clickNav(navIdx, () => openFlag(f))) : {})}
        title={n ? "Click to open the file" : ""}
        onContextMenu={(e) =>
          openMenu(e, {
            copyText: f.value,
            extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
          })
        }
      >
        <code className="flag-val">{f.value}</code>
        {candidate && <span className="reason-chip warn">candidate</span>}
        <span className="muted small">{flagLocationText(f)}</span>
      </div>
    );
  };
  const [rulesOpen, setRulesOpen] = useState(false);

  return (
    <div className="triage-wrap">
      <div className="triage-toolbar">
        <label className="chk" title="Scan logical volume bytes (including slack/LUKS/VDI/VMDK/LVM)">
          <input type="checkbox" checked={!quick} onChange={(e) => setQuick(!e.target.checked)} />
          scan volume bytes
        </label>
        <label className="chk" title="Search all sources">
          <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} />
          all sources
        </label>
        <div className="spacer" />
        <button
          className="btn"
          onClick={() => setRulesOpen(true)}
          title="Configure interesting-file rules"
        >
          Rules…
        </button>
        <button className="btn btn-primary" onClick={onRun} disabled={busy}>
          {busy ? "Running…" : "Run triage"}
        </button>
      </div>
      {!res ? (
        <div className="muted pad">
          Click “Run triage” to look for flags, suspicious names, and deleted files.
        </div>
      ) : (
        <div
          className="triage-body"
          data-scope="triage"
          onContextMenu={(e) => openMenu(e)}
        >
          <div className="triage-stats muted small">
            {res.stats.volumes_scanned} volumes scanned · {res.stats.volumes_skipped} skipped ·{" "}
            {res.stats.files_scanned} files ({fmtSize(res.stats.bytes_file_scanned)}) ·{" "}
            {fmtSize(res.stats.bytes_raw_scanned)} volume bytes · {res.stats.elapsed_ms} ms
            {res.quick ? " · quick" : ""}
          </div>
          {res.notes.length > 0 && (
            <div className="triage-notes">
              {res.notes.map((n, i) => (
                <div key={i} className="note">{n}</div>
              ))}
            </div>
          )}
          <div className="triage-sec">
            <h3>Flags ({flags.length})</h3>
            {flags.length === 0 && <div className="muted small pad">(no flags found)</div>}
            {flags.map((f, i) => renderFlagRow(f, i, false, flagNav[i]))}
          </div>
          <div className="triage-sec">
            <h3>Flag candidates ({flagCandidates.length})</h3>
            <div className="muted small pad">
              Possible `prefix{"{body}"}` patterns from unknown prefixes. Verify before treating as flags.
            </div>
            {flagCandidates.length === 0 && <div className="muted small pad">(no flag candidates)</div>}
            {flagCandidates.map((f, i) => renderFlagRow(f, i, true, candNav[i]))}
          </div>
          <div className="triage-sec">
            <h3>Suspicious names ({res.suspicious.length})</h3>
            {res.suspicious.length === 0 && <div className="muted small pad">(no suspicious names)</div>}
            {res.suspicious.map((n, i) => {
              const node = findingNode(n.source_id, n.volume_id, n.path, n.node_id, n.deleted, n.size);
              const navIdx = suspNav[i];
              return (
                <div
                  key={`${n.node_id}-${i}`}
                  id={`triage-nav-${navIdx}`}
                  className={"triage-row clickable" + (cursor === navIdx ? " kbd-sel" : "")}
                  {...rowProps(() => clickNav(navIdx, () => openName(n)))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyName: n.name,
                      copyPath: n.path,
                      extra: [downloadItem(node, onDownload), seeInMainItem(node, seeInMain)],
                    })
                  }
                >
                  <span className="reason-chip">{n.reason}</span>
                  <span className="mono small">
                    src{n.source_id}:{n.path}
                  </span>
                  {n.deleted && <span className="tag-del">deleted</span>}
                  <span className="muted small">{fmtSize(n.size)}</span>
                </div>
              );
            })}
          </div>
          <div className="triage-sec">
            <h3>Extension mismatch ({mismatch.length})</h3>
            {mismatch.length === 0 && <div className="muted small pad">(no extension mismatch)</div>}
            {mismatch.map((m, i) => {
              const node = findingNode(m.source_id, m.volume_id, m.path, m.node_id, m.deleted, m.size);
              const navIdx = mismatchNav[i];
              return (
                <div
                  key={`${m.node_id}-${i}`}
                  id={`triage-nav-${navIdx}`}
                  className={"triage-row clickable" + (cursor === navIdx ? " kbd-sel" : "")}
                  {...rowProps(() => clickNav(navIdx, () => openMismatch(m)))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyName: m.name,
                      copyPath: m.path,
                      extra: [downloadItem(node, onDownload), seeInMainItem(node, seeInMain)],
                    })
                  }
                >
                  <span className="reason-chip warn">mismatch</span>
                  <span className="mono small">src{m.source_id}:{m.path}</span>
                  <span className="muted small">{m.file_type} · {m.reason}</span>
                </div>
              );
            })}
          </div>
          <div className="triage-sec">
            <h3>Encrypted ({encrypted.length})</h3>
            {encrypted.length === 0 && <div className="muted small pad">(no encrypted files detected)</div>}
            {encrypted.map((e, i) => {
              const node = findingNode(e.source_id, e.volume_id, e.path, e.node_id, e.deleted, e.size);
              const navIdx = encNav[i];
              return (
                <div
                  key={`${e.node_id}-${i}`}
                  id={`triage-nav-${navIdx}`}
                  className={"triage-row clickable" + (cursor === navIdx ? " kbd-sel" : "")}
                  {...rowProps(() => clickNav(navIdx, () => openEncrypted(e)))}
                  title="Click to open the file"
                  onContextMenu={(ev) =>
                    openMenu(ev, {
                      copyName: e.name,
                      copyPath: e.path,
                      extra: [downloadItem(node, onDownload), seeInMainItem(node, seeInMain)],
                    })
                  }
                >
                  <span className="reason-chip warn">encrypted</span>
                  <span className="mono small">src{e.source_id}:{e.path}</span>
                  <span className="muted small">{e.reason} · {fmtSize(e.size)}</span>
                </div>
              );
            })}
          </div>
          <div className="triage-sec">
            <h3>Interesting files ({interesting.length})</h3>
            {interesting.length === 0 && <div className="muted small pad">(no interesting files)</div>}
            {interesting.map((n, i) => {
              const node = findingNode(n.source_id, n.volume_id, n.path, n.node_id, n.deleted, n.size);
              const navIdx = intNav[i];
              return (
                <div
                  key={`${n.node_id}-${i}`}
                  id={`triage-nav-${navIdx}`}
                  className={"triage-row clickable" + (cursor === navIdx ? " kbd-sel" : "")}
                  {...rowProps(() => clickNav(navIdx, () => openName(n)))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyName: n.name,
                      copyPath: n.path,
                      extra: [downloadItem(node, onDownload), seeInMainItem(node, seeInMain)],
                    })
                  }
                >
                  <span className="reason-chip">{n.reason.replace(/^interesting:/, "")}</span>
                  <span className="mono small">src{n.source_id}:{n.path}</span>
                  {n.deleted && <span className="tag-del">deleted</span>}
                  <span className="muted small">{fmtSize(n.size)}</span>
                </div>
              );
            })}
          </div>
          <div className="triage-sec">
            <h3>Deleted files ({res.deleted.length})</h3>
            {res.deleted.length === 0 && <div className="muted small pad">(no deleted files)</div>}
            {res.deleted.map((d, i) => {
              const node = findingNode(d.source_id, d.volume_id, d.path, d.node_id, true, d.size);
              const navIdx = delNav[i];
              return (
                <div
                  key={`${d.node_id}-${i}`}
                  id={`triage-nav-${navIdx}`}
                  className={"triage-row clickable" + (cursor === navIdx ? " kbd-sel" : "")}
                  {...rowProps(() => clickNav(navIdx, () => openDeleted(d)))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyName: d.name,
                      copyPath: d.path,
                      extra: [downloadItem(node, onDownload), seeInMainItem(node, seeInMain)],
                    })
                  }
                >
                  <span className="mono small">
                    src{d.source_id}:{d.path}
                  </span>
                  <span className="muted small">
                    {fmtSize(d.size)} · {fmtTime(d.mtime)}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      )}
      {rulesOpen && <RulesModal onClose={() => setRulesOpen(false)} />}
    </div>
  );
});

type InterestingRule = {
  id: string;
  reason: string;
  extensions: string[];
  names: string[];
  paths: string[];
};

type RulesResp = {
  builtin: InterestingRule[];
  custom: InterestingRule[];
  env_file?: string | null;
};

function RulesModal({ onClose }: { onClose: () => void }) {
  const [builtin, setBuiltin] = useState<InterestingRule[]>([]);
  const [custom, setCustom] = useState<InterestingRule[]>([]);
  const [envFile, setEnvFile] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancel = false;
    api<RulesResp>("/api/rules")
      .then((r) => {
        if (cancel) return;
        setBuiltin(r.builtin ?? []);
        setCustom(r.custom ?? []);
        setEnvFile(r.env_file ?? null);
      })
      .catch((e) => {
        if (!cancel) setErr(String(e).replace(/^Error:\s*/, ""));
      })
      .finally(() => {
        if (!cancel) setLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, []);

  const patch = (idx: number, field: "id" | "reason", value: string) => {
    setCustom((prev) => prev.map((r, i) => (i === idx ? { ...r, [field]: value } : r)));
  };
  const patchList = (idx: number, field: "extensions" | "names" | "paths", value: string) => {
    const list = value
      .split(",")
      .map((x) => x.trim())
      .filter(Boolean);
    setCustom((prev) => prev.map((r, i) => (i === idx ? { ...r, [field]: list } : r)));
  };

  const save = async () => {
    setBusy(true);
    setErr(null);
    setMsg(null);
    try {
      const r = await api<{ rules: InterestingRule[] }>("/api/rules", {
        method: "PUT",
        body: JSON.stringify({ rules: custom }),
      });
      setCustom(r.rules ?? custom);
      setMsg("Rules saved. Run triage again to apply them.");
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal rules-modal" role="dialog" aria-modal="true" aria-label="Interesting-file rules">
        <div className="modal-head">
          <h3>Interesting-file rules</h3>
          <div className="spacer" />
          <button className="btn small" onClick={onClose}>
            Close
          </button>
        </div>
        <div className="rules-body">
          {loading && <div className="muted pad">Loading rules…</div>}
          {err && <div className="browse-err">{err}</div>}
          {!loading && (
            <>
              <div className="rules-intro muted small">
                Rules match by extension, exact file name, or case-insensitive path substring. Custom
                rules are stored per case in the case database; built-in rules always apply.
                {envFile && (
                  <>
                    {" "}
                    Additional rules file from <code>FORLITE_RULES</code>: <code>{envFile}</code>.
                  </>
                )}
              </div>

              <div className="rules-sec-title">Custom rules</div>
              {custom.length === 0 && (
                <div className="muted small pad">No custom rules. Click “Add rule” to define one.</div>
              )}
              {custom.map((r, i) => (
                <div key={i} className="rule-card">
                  <div className="rule-row">
                    <label>
                      Id
                      <input
                        className="input"
                        value={r.id}
                        placeholder="e.g. my-notes"
                        onChange={(e) => patch(i, "id", e.target.value)}
                      />
                    </label>
                    <label>
                      Reason
                      <input
                        className="input"
                        value={r.reason}
                        placeholder="interesting:my-notes"
                        onChange={(e) => patch(i, "reason", e.target.value)}
                      />
                    </label>
                    <button
                      className="btn small"
                      onClick={() => setCustom((prev) => prev.filter((_, j) => j !== i))}
                      title="Remove this rule"
                    >
                      Remove
                    </button>
                  </div>
                  <div className="rule-row three">
                    <label>
                      Extensions (comma separated)
                      <input
                        className="input mono"
                        value={r.extensions.join(", ")}
                        placeholder="txt, md"
                        onChange={(e) => patchList(i, "extensions", e.target.value)}
                      />
                    </label>
                    <label>
                      Exact names
                      <input
                        className="input mono"
                        value={r.names.join(", ")}
                        placeholder="notes.txt"
                        onChange={(e) => patchList(i, "names", e.target.value)}
                      />
                    </label>
                    <label>
                      Path substrings
                      <input
                        className="input mono"
                        value={r.paths.join(", ")}
                        placeholder="/.ssh/"
                        onChange={(e) => patchList(i, "paths", e.target.value)}
                      />
                    </label>
                  </div>
                </div>
              ))}
              <button
                className="btn small"
                onClick={() =>
                  setCustom((prev) => [
                    ...prev,
                    { id: "", reason: "", extensions: [], names: [], paths: [] },
                  ])
                }
              >
                + Add rule
              </button>

              {builtin.length > 0 && (
                <details className="rules-builtin">
                  <summary>Built-in rules ({builtin.length})</summary>
                  <div className="rules-builtin-list">
                    {builtin.map((r) => (
                      <div key={r.id} className="rule-builtin-row">
                        <span className="mono small">{r.id}</span>
                        <span className="muted small">{r.reason}</span>
                        <span className="mono small">
                          {[
                            r.extensions.length ? `ext: ${r.extensions.join(", ")}` : "",
                            r.names.length ? `name: ${r.names.join(", ")}` : "",
                            r.paths.length ? `path: ${r.paths.join(", ")}` : "",
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </span>
                      </div>
                    ))}
                  </div>
                </details>
              )}
              {msg && <div className="rules-msg">{msg}</div>}
            </>
          )}
        </div>
        <div className="rules-foot">
          <div className="spacer" />
          <button className="btn" onClick={onClose}>
            Close
          </button>
          <button className="btn btn-primary" onClick={() => void save()} disabled={busy || loading}>
            {busy ? "Saving…" : "Save rules"}
          </button>
        </div>
      </div>
    </div>
  );
}

function flagLocationText(f: FlagFinding): string {
  return f.locations
    .map((l) => {
      const bits: string[] = [l.kind];
      if (l.path) bits.push(`src${f.source_id}:${l.path}${l.deleted ? " [deleted]" : ""}`);
      if (l.offset !== undefined) bits.push(`offset=0x${l.offset.toString(16)}`);
      if (l.in_file_offset !== undefined) bits.push(`file_offset=0x${l.in_file_offset.toString(16)}`);
      return bits.join(" ");
    })
    .join("; ");
}

// ---------------- Report (interactive JSON) ----------------

export type ReportData = {
  title: string;
  generated_at: number;
  case_path: string;
  schema_version: number;
  sources: {
    id: number;
    path: string;
    format: string;
    size: number;
    state: string;
    volumes: {
      id: number;
      idx: number;
      fs_type: string;
      label?: string | null;
      name?: string | null;
      uuid?: string | null;
      offset: number;
      length: number;
      stats: { total: number; dirs: number; files: number; deleted: number; bytes: number };
      luks_status: string;
    }[];
  }[];
  totals: {
    sources: number;
    volumes: number;
    nodes: number;
    dirs: number;
    files: number;
    deleted: number;
    bytes: number;
    flags: number;
    suspicious: number;
    deleted_files: number;
    mismatch?: number;
    encrypted?: number;
    interesting?: number;
    notes?: number;
  };
  tags: { label: string; path: string; name: string; source_id: number; volume_id: number; deleted: boolean }[];
  notes?: { id: number; node_id: number; body: string; created_at: number; updated_at: number; path: string; name: string; source_id: number; volume_id: number; deleted: boolean }[];
  timeline: { min_mtime?: number; max_mtime?: number; dated_files: number };
  triage: TriageReport;
};

export function ReportView({
  sourceId,
  onOpen,
  openMenu,
}: {
  sourceId: number | null;
  onOpen: (n: Node) => void;
  openMenu: OpenMenu;
}) {
  const [quick, setQuick] = useState(false);
  const [all, setAll] = useState(true);
  const [fmt, setFmt] = useState<"md" | "html" | "json">("md");
  const [data, setData] = useState<ReportData | null>(null);
  const [busy, setBusy] = useState(false);
  const [dlBusy, setDlBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const paramsFor = (format: string) => {
    const params = new URLSearchParams({ format, quick: String(quick) });
    if (!all && sourceId) params.set("source_id", String(sourceId));
    return params;
  };

  const generate = async () => {
    setBusy(true);
    setErr(null);
    try {
      const r = await apiText(`/api/report?${paramsFor("json").toString()}`, { timeoutMs: 0 });
      setData(JSON.parse(r.text) as ReportData);
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setBusy(false);
    }
  };

  const download = async () => {
    setDlBusy(true);
    setErr(null);
    try {
      const r = await apiText(`/api/report?${paramsFor(fmt).toString()}`, { timeoutMs: 0 });
      const mime = fmt === "html" ? "text/html" : fmt === "json" ? "application/json" : "text/markdown";
      const blob = new Blob([r.text], { type: `${mime};charset=utf-8` });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `report.forlite.${fmt === "md" ? "md" : fmt}`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setDlBusy(false);
    }
  };

  const tagNode = (t: ReportData["tags"][number]): Node => ({
    id: 0,
    inode: 0,
    name: t.name,
    path: t.path,
    kind: 1,
    size: 0,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: 0,
    deleted: t.deleted,
    volume_id: t.volume_id,
    source_id: t.source_id,
  });
  const pathNode = (
    source_id: number,
    volume_id: number,
    path: string,
    name: string | undefined,
    node_id: number | undefined,
    deleted: boolean,
    size = 0
  ): Node => ({
    id: node_id ?? 0,
    inode: 0,
    name: name ?? path.split("/").pop() ?? path,
    path,
    kind: 1,
    size,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: 0,
    deleted,
    volume_id,
    source_id,
  });

  return (
    <div className="report-wrap">
      <div className="triage-toolbar">
        <label className="chk" title="Quick triage without scanning volume bytes">
          <input type="checkbox" checked={quick} onChange={(e) => setQuick(e.target.checked)} />
          quick triage
        </label>
        <label className="chk" title="Include all sources">
          <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} />
          all sources
        </label>
        <div className="spacer" />
        <button className="btn btn-primary" onClick={() => void generate()} disabled={busy}>
          {busy ? "Generating…" : data ? "Refresh report" : "Generate report"}
        </button>
        <label className="chk" title="Download format">
          Format
          <Dropdown
            className="mini-dropdown"
            value={fmt}
            ariaLabel="Download format"
            options={[
              { value: "md", label: "Markdown" },
              { value: "html", label: "HTML" },
              { value: "json", label: "JSON" },
            ]}
            onChange={(v) => setFmt(v as "md" | "html" | "json")}
          />
        </label>
        <button className="btn" onClick={() => void download()} disabled={dlBusy}>
          {dlBusy ? "Downloading…" : "Download"}
        </button>
      </div>
      {err && <div className="browse-err">{err}</div>}
      {!data ? (
        <div className="muted pad">
          Click “Generate report” to build an interactive summary from the case database: sources, volumes,
          tags, timeline, and triage findings. Click a path to preview the file in the right panel. Use
          Download for Markdown, HTML, or JSON.
        </div>
      ) : (
        <div
          className="report-interactive"
          data-scope="report"
          onContextMenu={(e) => openMenu(e)}
        >
          <div className="report-meta muted small">
            Generated {fmtTime(data.generated_at)} · schema v{data.schema_version} ·{" "}
            {data.totals.sources} sources · {data.totals.volumes} volumes
          </div>
          <div className="kpi-row">
            <div className="kpi"><label>Entries</label><b>{data.totals.nodes.toLocaleString()}</b></div>
            <div className="kpi"><label>Files</label><b>{data.totals.files.toLocaleString()}</b></div>
            <div className="kpi"><label>Dirs</label><b>{data.totals.dirs.toLocaleString()}</b></div>
            <div className="kpi"><label>Deleted</label><b>{data.totals.deleted.toLocaleString()}</b></div>
            <div className="kpi"><label>Bytes</label><b>{fmtSize(data.totals.bytes)}</b></div>
            <div className="kpi"><label>Tags</label><b>{data.tags.length}</b></div>
            <div className="kpi"><label>Flags</label><b>{data.totals.flags}</b></div>
            <div className="kpi"><label>Suspicious</label><b>{data.totals.suspicious}</b></div>
          </div>

          <h3 className="report-h">Sources &amp; volumes</h3>
          {data.sources.map((s) => (
            <div key={s.id} className="report-source">
              <div className="mono small">
                #{s.id} {s.path} · {s.format} · {fmtSize(s.size)} · {s.state}
              </div>
              <table className="tbl report-tbl">
                <thead>
                  <tr>
                    <th>Vol</th>
                    <th>FS</th>
                    <th>Label</th>
                    <th className="num">Offset</th>
                    <th className="num">Length</th>
                    <th className="num">Entries</th>
                    <th className="num">Files</th>
                    <th className="num">Deleted</th>
                    <th>LUKS</th>
                  </tr>
                </thead>
                <tbody>
                  {s.volumes.map((v) => (
                    <tr key={v.id}>
                      <td className="mono">#{v.id}</td>
                      <td className="mono">{v.fs_type}</td>
                      <td>{v.label ?? "—"}</td>
                      <td className="num">{v.offset}</td>
                      <td className="num">{fmtSize(v.length)}</td>
                      <td className="num">{v.stats.total.toLocaleString()}</td>
                      <td className="num">{v.stats.files.toLocaleString()}</td>
                      <td className="num">{v.stats.deleted.toLocaleString()}</td>
                      <td>{v.luks_status}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ))}

          <h3 className="report-h">Timeline</h3>
          <div className="small">
            {data.timeline.min_mtime
              ? `${fmtTime(data.timeline.min_mtime)} → ${fmtTime(data.timeline.max_mtime)} (${data.timeline.dated_files} dated files)`
              : "No dated files."}
          </div>

          <h3 className="report-h">Tags ({data.tags.length})</h3>
          {data.tags.length === 0 && <div className="muted small">No tags.</div>}
          {data.tags.length > 0 && (
            <table className="tbl report-tbl">
              <thead>
                <tr>
                  <th className="col-tag">Label</th>
                  <th>Path</th>
                  <th className="col-src">Source</th>
                </tr>
              </thead>
              <tbody>
                {data.tags.map((t, i) => (
                  <tr
                    key={`${t.label}-${t.path}-${i}`}
                    className={"row" + (t.deleted ? " deleted" : "")}
                    {...rowProps(() => onOpen(tagNode(t)))}
                    onContextMenu={(e) => openMenu(e, { copyPath: t.path })}
                  >
                    <td><span className="chip">{t.label}</span></td>
                    <td className="namecell"><span className="path-text">{t.path}</span></td>
                    <td className="mono">#{t.source_id}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          <h3 className="report-h">Triage flags ({data.triage.flags.length})</h3>
          {data.triage.flags.length === 0 && <div className="muted small">No flags found.</div>}
          {data.triage.flags.map((f, i) => {
            const loc = f.locations.find((l) => l.path);
            const path = f.path ?? loc?.path;
            const node = path
              ? pathNode(f.source_id, f.volume_id, path, undefined, f.node_id ?? loc?.node_id, f.deleted)
              : null;
            return (
              <div
                key={`${f.value}-${i}`}
                className={"triage-row" + (node ? " clickable" : "")}
                {...(node ? rowProps(() => onOpen(node)) : {})}
                onContextMenu={(e) => openMenu(e, { copyText: f.value })}
              >
                <code className="flag-val">{f.value}</code>
                <span className="muted small">{flagLocationText(f)}</span>
              </div>
            );
          })}

          <h3 className="report-h">Suspicious names ({data.triage.suspicious.length})</h3>
          {data.triage.suspicious.length === 0 && <div className="muted small">None.</div>}
          {data.triage.suspicious.map((n, i) => (
            <div
              key={`${n.node_id}-${i}`}
              className="triage-row clickable"
              {...rowProps(() =>
                onOpen(pathNode(n.source_id, n.volume_id, n.path, n.name, n.node_id, n.deleted, n.size))
              )}
              onContextMenu={(e) => openMenu(e, { copyPath: n.path })}
            >
              <span className="reason-chip">{n.reason}</span>
              <span className="mono small">src{n.source_id}:{n.path}</span>
              {n.deleted && <span className="tag-del">deleted</span>}
            </div>
          ))}

          <h3 className="report-h">Extension mismatch ({(data.triage.mismatch ?? []).length})</h3>
          {(data.triage.mismatch ?? []).length === 0 && <div className="muted small">None.</div>}
          {(data.triage.mismatch ?? []).map((m, i) => (
            <div
              key={`${m.node_id}-${i}`}
              className="triage-row clickable"
              {...rowProps(() =>
                onOpen(pathNode(m.source_id, m.volume_id, m.path, m.name, m.node_id, m.deleted, m.size))
              )}
              onContextMenu={(e) => openMenu(e, { copyPath: m.path })}
            >
              <span className="reason-chip warn">mismatch</span>
              <span className="mono small">src{m.source_id}:{m.path}</span>
              <span className="muted small">{m.file_type} · {m.reason}</span>
            </div>
          ))}

          <h3 className="report-h">Encrypted files ({(data.triage.encrypted ?? []).length})</h3>
          {(data.triage.encrypted ?? []).length === 0 && <div className="muted small">None.</div>}
          {(data.triage.encrypted ?? []).map((e, i) => (
            <div
              key={`${e.node_id}-${i}`}
              className="triage-row clickable"
              {...rowProps(() =>
                onOpen(pathNode(e.source_id, e.volume_id, e.path, e.name, e.node_id, e.deleted, e.size))
              )}
              onContextMenu={(ev) => openMenu(ev, { copyPath: e.path })}
            >
              <span className="reason-chip warn">encrypted</span>
              <span className="mono small">src{e.source_id}:{e.path}</span>
              <span className="muted small">{e.reason}</span>
            </div>
          ))}

          <h3 className="report-h">Interesting files ({(data.triage.interesting ?? []).length})</h3>
          {(data.triage.interesting ?? []).length === 0 && <div className="muted small">None.</div>}
          {(data.triage.interesting ?? []).map((n, i) => (
            <div
              key={`${n.node_id}-${i}`}
              className="triage-row clickable"
              {...rowProps(() =>
                onOpen(pathNode(n.source_id, n.volume_id, n.path, n.name, n.node_id, n.deleted, n.size))
              )}
              onContextMenu={(e) => openMenu(e, { copyPath: n.path })}
            >
              <span className="reason-chip">{n.reason.replace(/^interesting:/, "")}</span>
              <span className="mono small">src{n.source_id}:{n.path}</span>
              {n.deleted && <span className="tag-del">deleted</span>}
            </div>
          ))}

          {(data.notes ?? []).length > 0 && (
            <>
              <h3 className="report-h">Analyst notes ({(data.notes ?? []).length})</h3>
              {(data.notes ?? []).map((n) => (
                <div
                  key={n.id}
                  className="triage-row clickable"
                  {...rowProps(() =>
                    onOpen(pathNode(n.source_id, n.volume_id, n.path, n.name, n.node_id, n.deleted))
                  )}
                  onContextMenu={(e) => openMenu(e, { copyName: n.name, copyPath: n.path })}
                >
                  <span className="reason-chip">note</span>
                  <span className="mono small">src{n.source_id}:{n.path}</span>
                  <span className="small">{n.body}</span>
                </div>
              ))}
            </>
          )}

          <h3 className="report-h">Deleted files ({data.triage.deleted.length})</h3>
          {data.triage.deleted.length === 0 && <div className="muted small">None.</div>}
          {data.triage.deleted.map((d, i) => (
            <div
              key={`${d.node_id}-${i}`}
              className="triage-row clickable"
              {...rowProps(() =>
                onOpen(pathNode(d.source_id, d.volume_id, d.path, d.name, d.node_id, true, d.size))
              )}
              onContextMenu={(e) => openMenu(e, { copyPath: d.path })}
            >
              <span className="mono small">src{d.source_id}:{d.path}</span>
              <span className="muted small">{fmtSize(d.size)} · {fmtTime(d.mtime)}</span>
            </div>
          ))}

          {data.triage.notes.length > 0 && (
            <>
              <h3 className="report-h">Notes</h3>
              <div className="triage-notes">
                {data.triage.notes.map((note, i) => (
                  <div key={i} className="note">{note}</div>
                ))}
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

// ---------------- Raw scan (Grep) ----------------

export const GrepView = memo(function GrepView({
  res,
  busy,
  onHit,
  openMenu,
}: {
  res: GrepResult | null;
  busy: boolean;
  onHit: (s: GrepSource, h: GrepHit) => void;
  openMenu: OpenMenu;
}) {
  if (busy) return <div className="muted pad">Scanning raw bytes… (parallel across all cores)</div>;
  if (!res) return <div className="muted pad">Enter a pattern, then click “Scan image”.</div>;
  const rows: { s: GrepSource; h: GrepHit; j: number }[] = [];
  let totalHits = 0;
  for (const s of res.sources) {
    totalHits += s.hits.length;
    s.hits.forEach((h, j) => rows.push({ s, h, j }));
  }
  if (rows.length === 0) return <div className="muted pad">No raw byte matches.</div>;
  return (
    <VirtualTable
      count={rows.length}
      colSpan={4}
      rowHeight={34}
      className="rawscan-tbl"
      wrapProps={{ "data-scope": "rawscan", onContextMenu: (e) => openMenu(e) }}
      colgroup={
        <colgroup>
          <col className="col-srcfile" />
          <col className="col-offset" />
          <col className="col-pattern" />
          <col />
        </colgroup>
      }
      head={
        <tr>
          <th>Source</th>
          <th>Offset</th>
          <th>Pattern</th>
          <th>Context</th>
        </tr>
      }
      renderRow={(i) => {
        const { s, h, j } = rows[i];
        const base = s.work_path.split("/").pop() || s.work_path;
        return (
          <tr
            key={`${s.source_id}-${j}`}
            className="row"
            {...rowProps(() => onHit(s, h))}
            onContextMenu={(e) =>
              openMenu(e, {
                copyText: `${base}  0x${h.offset.toString(16)}  ${h.pattern_text}  ${h.context}`,
                extra: [
                  {
                    label: "See in Main",
                    disabled: true,
                    title: "Raw hits cannot be mapped to a file node yet",
                  },
                ],
              })
            }
          >
            <td className="mono" title={s.work_path}>
              {base}
              {s.source_id ? ` (#${s.source_id})` : ""}
            </td>
            <td className="mono">0x{h.offset.toString(16)}</td>
            <td className="mono hit-pat">{h.pattern_text}</td>
            <td className="mono hit-ctx" title={h.context}>{h.context}</td>
          </tr>
        );
      }}
    />
  );
});

export function GrepSummary({ res }: { res: GrepResult | null }) {
  if (!res) return null;
  const hits = res.sources.reduce((a, s) => a + s.hits.length, 0);
  const bytes = res.sources.reduce((a, s) => a + s.bytes, 0);
  const ms = res.sources.reduce((a, s) => a + s.elapsed_ms, 0);
  const truncated = res.sources.some((s) => s.truncated);
  return (
    <span className="muted small mono">
      {hits} hits · {fmtSize(bytes)} · {ms} ms{truncated ? " · truncated" : ""}
    </span>
  );
}

export function RawHitPreview({
  hit,
  onClose,
  openMenu,
}: {
  hit: { source_id: number; offset: number; pattern_text: string; context: string; work_path: string };
  onClose: () => void;
  openMenu: OpenMenu;
}) {
  const [data, setData] = useState<RawSlice | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let cancel = false;
    setData(null);
    setErr(null);
    const params = new URLSearchParams({
      source_id: String(hit.source_id),
      offset: String(hit.offset),
      len: "256",
    });
    api<RawSlice>(`/api/rawslice?${params.toString()}`)
      .then((r) => {
        if (!cancel) setData(r);
      })
      .catch((e) => {
        if (!cancel) setErr(String(e).replace(/^Error:\s*/, ""));
      });
    return () => {
      cancel = true;
    };
  }, [hit.source_id, hit.offset]);
  const bytes = useMemo(() => (data ? b64ToBytes(data.data_base64) : null), [data]);
  return (
    <div className="pv">
      <div className="pv-head">
        <div className="pv-title">
          <div className="pv-name">Raw scan hit</div>
          <div className="pv-path mono" title={hit.work_path}>{hit.work_path}</div>
        </div>
        <button className="icon-btn pv-close" onClick={onClose} aria-label="Close preview" title="Close preview">
          ×
        </button>
      </div>
      <div
        className="pv-meta grouped"
        data-scope="rawhitinfo"
        onContextMenu={(e) =>
          openMenu(e, {
            copyText: `source=${hit.work_path}\noffset=0x${hit.offset.toString(16)}\npattern=${hit.pattern_text}\ncontext=${hit.context}`,
          })
        }
      >
        <div className="pv-group">
          <div className="pv-group-title">Hit</div>
          <div className="pv-grid two">
            <div>
              <label>Offset</label>
              <span className="mono">0x{hit.offset.toString(16)} ({hit.offset})</span>
            </div>
            <div>
              <label>Pattern</label>
              <span className="mono">{hit.pattern_text}</span>
            </div>
            <div className="span2">
              <label>Context</label>
              <span className="mono" title={hit.context}>{hit.context}</span>
            </div>
          </div>
        </div>
      </div>
      <div className="tabs">
        <span className="tab active">Hex around offset</span>
      </div>
      <div
        className="pv-body pv-scope"
        data-scope="rawhithex"
        onContextMenu={(e) => openMenu(e)}
      >
        {err && <div className="muted pad">{err}</div>}
        {!data && !err && <div className="muted pad">Loading bytes…</div>}
        {bytes && (
          <>
            <div className="muted small pad">
              {bytes.length} bytes from 0x{hit.offset.toString(16)} (offset column is relative to this slice start)
            </div>
            <HexDump bytes={bytes} />
          </>
        )}
      </div>
    </div>
  );
}

// ---------------- Overview dashboard (M8) ----------------

const CHART_COLORS = [
  "var(--chart-1)",
  "var(--chart-2)",
  "var(--chart-3)",
  "var(--chart-4)",
  "var(--chart-5)",
  "var(--chart-6)",
  "var(--chart-7)",
];

function fmtGap(sec: number): string {
  if (sec >= 14 * 86400) return `${Math.max(1, Math.round(sec / (7 * 86400)))}w`;
  if (sec >= 86400) return `${Math.max(1, Math.round(sec / 86400))}d`;
  if (sec >= 3600) return `${Math.max(1, Math.round(sec / 3600))}h`;
  return `${Math.max(1, Math.round(sec / 60))}m`;
}

function activityTick(sec: number, hourly: boolean, daily: boolean) {
  const d = new Date(sec * 1000);
  const p = (x: number) => String(x).padStart(2, "0");
  if (hourly) {
    return {
      main: `${p(d.getHours())}:00`,
      sub: `${p(d.getMonth() + 1)}-${p(d.getDate())}`,
    };
  }
  if (daily) {
    return { main: `${p(d.getMonth() + 1)}-${p(d.getDate())}`, sub: "" };
  }
  return {
    main: `${String(d.getFullYear()).slice(2)}-${p(d.getMonth() + 1)}-${p(d.getDate())}`,
    sub: "",
  };
}

export function OverviewView({
  data,
  loading,
  error,
  sources,
  sourceFilter,
  onSourceFilter,
  onOpen,
  onGoto,
  onDrill,
  openMenu,
}: {
  data: Overview | null;
  loading: boolean;
  error: string | null;
  sources: Source[];
  sourceFilter: number | null;
  onSourceFilter: (id: number | null) => void;
  onOpen: (n: Node) => void;
  onGoto: (
    p: "main" | "timeline" | "artifacts" | "annotations" | "triage" | "report",
    sub?: "tags" | "notes"
  ) => void;
  onDrill: (from: number, to: number) => void;
  openMenu: OpenMenu;
}) {
  const [extOpen, setExtOpen] = useState(false);
  const [tlTip, setTlTip] = useState<{
    start: number;
    end: number;
    allocated: number;
    deleted: number;
    x: number;
    y: number;
  } | null>(null);
  const [srcMenuOpen, setSrcMenuOpen] = useState(false);
  const [srcDraft, setSrcDraft] = useState<number | null>(null);
  const srcMenuRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!extOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setExtOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [extOpen]);
  useEffect(() => {
    if (!srcMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (srcMenuRef.current && !srcMenuRef.current.contains(e.target as HTMLElement)) {
        setSrcMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setSrcMenuOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [srcMenuOpen]);

  if (loading && !data) return <div className="muted pad">Loading overview…</div>;
  if (error && !data) return <div className="muted pad">{error}</div>;
  if (!data) return <div className="muted pad">No overview data.</div>;

  const fileNode = (f: { node_id: number; volume_id: number; source_id: number; path: string; name: string; size?: number; mtime?: number; deleted?: boolean }): Node => ({
    id: f.node_id,
    inode: 0,
    name: f.name,
    path: f.path,
    kind: 1,
    size: f.size ?? 0,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: f.mtime ?? 0,
    deleted: !!f.deleted,
    volume_id: f.volume_id,
    source_id: f.source_id,
  });

  const hist = data.histogram;
  const histMax = Math.max(1, ...hist.map((b) => b.allocated + b.deleted));
  const volMax = Math.max(1, ...data.per_volume.map((v) => v.files + v.deleted));
  const span = Math.max(0, (data.timeline_max ?? 0) - (data.timeline_min ?? 0));
  const hourly = span <= 2 * 86400;
  const daily = span <= 90 * 86400;
  const labelEvery = Math.max(1, Math.ceil(hist.length / 14));

  const exts = data.extensions;
  const extTotal = exts.reduce((sum, e) => sum + e.count, 0);
  const donutR = 44;
  const donutC = 2 * Math.PI * donutR;
  let donutAcc = 0;
  const donutSegs = exts.map((e, i) => {
    const frac = extTotal > 0 ? e.count / extTotal : 0;
    const len = frac * donutC;
    const seg = {
      ...e,
      color: CHART_COLORS[i % CHART_COLORS.length],
      pct: frac * 100,
      len,
      offset: donutAcc,
    };
    donutAcc += len;
    return seg;
  });
  const donutGraphic = (
    <>
      <svg className="donut" viewBox="0 0 120 120" role="img" aria-label="File types donut chart">
        <circle cx="60" cy="60" r={donutR} fill="none" stroke="var(--bg)" strokeWidth="15" />
        {donutSegs.map((seg) => (
          <circle
            key={seg.name}
            cx="60"
            cy="60"
            r={donutR}
            fill="none"
            stroke={seg.color}
            strokeWidth="15"
            strokeDasharray={`${seg.len} ${donutC - seg.len}`}
            strokeDashoffset={-seg.offset}
            transform="rotate(-90 60 60)"
          >
            <title>{`${seg.name}: ${seg.count.toLocaleString()} files (${seg.pct.toFixed(1)}%)`}</title>
          </circle>
        ))}
      </svg>
      <div className="donut-center">
        <b>{data.files.toLocaleString()}</b>
        <span>files</span>
      </div>
    </>
  );
  const selectedSource = sources.find((s) => s.id === sourceFilter);
  const scopeLabel =
    sourceFilter == null
      ? "All sources"
      : selectedSource?.path ?? `Source #${sourceFilter}`;

  const errorSources = data.source_states.filter((s) => s.state === "error");

  const timelineItems: Array<
    | { kind: "bucket"; b: (typeof hist)[number]; index: number }
    | { kind: "gap"; from: number; to: number; secs: number; key: string }
  > = [];
  hist.forEach((b, index) => {
    if (index > 0) {
      const prev = hist[index - 1];
      const gapSecs = b.start - prev.end;
      if (gapSecs > 0) {
        timelineItems.push({
          kind: "gap",
          from: prev.end,
          to: b.start,
          secs: gapSecs,
          key: `gap-${prev.end}-${b.start}`,
        });
      }
    }
    timelineItems.push({ kind: "bucket", b, index });
  });
  const timelineCols = timelineItems
    .map((it) => (it.kind === "gap" ? "minmax(1.125rem, 0.55fr)" : "minmax(1.625rem, 1fr)"))
    .join(" ");

  if (data.sources === 0) {
    return (
      <div className="overview-wrap" data-scope="overview" onContextMenu={(e) => openMenu(e)}>
        <div className="empty">
          <h2>No evidence yet</h2>
          <p>Add an evidence image from the left sidebar or create a new case. Overview fills in after indexing.</p>
        </div>
      </div>
    );
  }

  return (
    <div className="overview-wrap" data-scope="overview" onContextMenu={(e) => openMenu(e)}>
      {data.indexing && (
        <div className="overview-banner">Indexing in progress — figures update after it finishes.</div>
      )}
      {data.locked.length > 0 && (
        <div className="overview-banner warn">
          <span>
            <b>{data.locked.length}</b> locked LUKS {data.locked.length === 1 ? "volume" : "volumes"}:{" "}
            <span className="mono">{data.locked.map((v) => `#${v.volume_id} ${v.fs_type} (src${v.source_id})`).join(", ")}</span>.{" "}
            {data.entries === 0
              ? "Unlock with the passphrase to index and inspect the contents."
              : "Unlock to index their contents."}
          </span>
          <button className="btn small" onClick={() => onGoto("triage")}>Open Triage</button>
        </div>
      )}
      {errorSources.length > 0 && (
        <div className="overview-banner warn">
          <span>
            Source indexing error:{" "}
            {errorSources.map((s) => `${s.path}${s.error ? ` (${s.error})` : ""}`).join("; ")}
          </span>
        </div>
      )}

      <div className="ov-toolbar">
        <span className="ov-scope muted small" title={scopeLabel}>
          Source: <b className="mono">{sourceFilter == null ? "All sources" : selectedSource?.path.split("/").pop() || scopeLabel}</b>
        </span>
        <div className="ov-source-menu" ref={srcMenuRef}>
          <button
            className={"icon-btn ov-gear-btn" + (srcMenuOpen ? " active" : "")}
            onClick={() => {
              setSrcDraft(sourceFilter);
              setSrcMenuOpen((v) => !v);
            }}
            aria-haspopup="dialog"
            aria-expanded={srcMenuOpen}
            aria-label="Choose overview source"
            title="Choose overview source"
          >
            <svg style={{ width: "1rem", height: "1rem" }} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1.08-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1.08 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
          </button>
          {srcMenuOpen && (
            <div className="ov-menu" role="dialog" aria-label="Choose overview source">
              <div className="ov-menu-list" role="radiogroup" aria-label="Overview source">
                <label className="radio-chk ov-menu-opt">
                  <input
                    type="radio"
                    name="ov-source"
                    checked={srcDraft === null}
                    onChange={() => setSrcDraft(null)}
                  />
                  <span className="mono ov-menu-name">All sources</span>
                  <span className="muted small">{sources.length}</span>
                </label>
                {sources.map((s) => (
                  <label key={s.id} className="radio-chk ov-menu-opt" title={s.path}>
                    <input
                      type="radio"
                      name="ov-source"
                      checked={srcDraft === s.id}
                      onChange={() => setSrcDraft(s.id)}
                    />
                    <span className="mono ov-menu-name">{s.path.split("/").pop() || s.path}</span>
                    <span className="muted small">#{s.id}</span>
                  </label>
                ))}
              </div>
              <div className="ov-menu-actions">
                <button className="btn small" onClick={() => setSrcMenuOpen(false)}>
                  Cancel
                </button>
                <button
                  className="btn small btn-primary"
                  onClick={() => {
                    onSourceFilter(srcDraft);
                    setSrcMenuOpen(false);
                  }}
                >
                  OK
                </button>
              </div>
            </div>
          )}
        </div>
      </div>

      <div className="kpi-row kpi-row-6">
        <div className="kpi"><label>Sources</label><b>{data.sources}</b></div>
        <div className="kpi"><label>Volumes</label><b>{data.volumes}</b></div>
        <div className="kpi"><label>Entries</label><b>{data.entries.toLocaleString()}</b></div>
        <div className="kpi"><label>Files</label><b>{data.files.toLocaleString()}</b></div>
        <div className="kpi"><label>Deleted</label><b>{data.deleted.toLocaleString()}</b></div>
        <div className="kpi"><label>Size</label><b>{fmtSize(data.bytes)}</b></div>
      </div>

      <section className="ov-card ov-hero">
        <div className="ov-hero-head">
          <div>
            <h3>
              Activity timeline{" "}
              <span className="muted small">{data.dated_files.toLocaleString()} dated files</span>
            </h3>
            <div className="ov-sub muted small">
              {data.timeline_min && data.timeline_max
                ? `${fmtTime(data.timeline_min)} → ${fmtTime(data.timeline_max)}`
                : "No dated files"}{" "}
              · activity buckets, idle gaps marked · click a bar to open Timeline
            </div>
          </div>
          <div className="tl-legend small">
            <span><i className="tl-swatch alloc" /> allocated</span>
            <span><i className="tl-swatch del" /> deleted</span>
          </div>
        </div>
        {hist.length === 0 ? (
          <div className="muted small pad">No dated files.</div>
        ) : (
          <div className="tl-chart">
            <div className="tl-yaxis mono small" aria-hidden="true">
              <span>{histMax.toLocaleString()}</span>
              <span>0</span>
            </div>
            <div className="tl-scroll">
              <div
                className="tl-plot"
                style={{ gridTemplateColumns: timelineCols }}
                role="group"
                aria-label="Timeline activity by active bucket"
              >
                {timelineItems.map((it) => {
                  if (it.kind === "gap") {
                    return (
                      <div
                        key={it.key}
                        className="tl-gap"
                        title={`No dated files between ${fmtTime(it.from)} and ${fmtTime(it.to)} (${fmtGap(it.secs)} gap)`}
                        aria-hidden="true"
                      >
                        <div className="tl-gap-area">
                          <span className="tl-gap-badge">{fmtGap(it.secs)} gap</span>
                        </div>
                        <div className="tl-gap-tick" />
                      </div>
                    );
                  }
                  const { b, index } = it;
                  const total = b.allocated + b.deleted;
                  const h = Math.max(2, (total / histMax) * 100);
                  const tick = activityTick(b.start, hourly, daily);
                  const show = hist.length <= 16 || index % labelEvery === 0 || index === hist.length - 1;
                  const rangeEnd = b.end > b.start + 60 ? ` – ${fmtTime(b.end)}` : "";
                  // Timeline query is inclusive; subtract 1s except for the last
                  // bucket (whose end is timeline_max and must be included).
                  const drillTo = index === hist.length - 1 ? b.end : Math.max(b.start, b.end - 1);
                  const drill = () => onDrill(b.start, drillTo);
                  const showTip = (e: ReactMouseEvent) =>
                    setTlTip({
                      start: b.start,
                      end: b.end,
                      allocated: b.allocated,
                      deleted: b.deleted,
                      x: e.clientX,
                      y: e.clientY,
                    });
                  const active =
                    tlTip != null &&
                    tlTip.start === b.start &&
                    tlTip.end === b.end &&
                    tlTip.allocated === b.allocated &&
                    tlTip.deleted === b.deleted;
                  return (
                    <div
                      key={b.start}
                      className={"tl-col clickable" + (active ? " active" : "")}
                      role="button"
                      tabIndex={0}
                      aria-label={`${fmtTime(b.start)}${rangeEnd}: ${b.allocated.toLocaleString()} allocated, ${b.deleted.toLocaleString()} deleted`}
                      onMouseMove={showTip}
                      onMouseEnter={showTip}
                      onMouseLeave={() => setTlTip(null)}
                      onFocus={(e) => {
                        const r = e.currentTarget.getBoundingClientRect();
                        setTlTip({
                          start: b.start,
                          end: b.end,
                          allocated: b.allocated,
                          deleted: b.deleted,
                          x: r.left + r.width / 2,
                          y: r.top,
                        });
                      }}
                      onBlur={() => setTlTip(null)}
                      onClick={() => {
                        setTlTip(null);
                        drill();
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          setTlTip(null);
                          drill();
                        }
                      }}
                    >
                      <div className="tl-bar-area">
                        <div className="tl-bar" style={{ height: `${h}%` }}>
                          <div
                            className="tl-seg alloc"
                            style={{ height: `${total > 0 ? (b.allocated / total) * 100 : 0}%` }}
                          />
                          {b.deleted > 0 && (
                            <div
                              className="tl-seg del"
                              style={{ height: `${total > 0 ? (b.deleted / total) * 100 : 0}%` }}
                            />
                          )}
                        </div>
                      </div>
                      <div className={"tl-tick" + (show ? "" : " hide")}>
                        <span className="tl-tick-main">{tick.main}</span>
                        {tick.sub && <span className="tl-tick-sub">{tick.sub}</span>}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        )}
      </section>
      {tlTip && (
        <div className="cluster-tip" style={{ left: tlTip.x + u(14), top: tlTip.y + u(14) }}>
          <div className="mono"><b>Activity bucket</b></div>
          <div className="mono">
            {fmtTime(tlTip.start)} → {fmtTime(tlTip.end)}
          </div>
          <div>
            <b>{(tlTip.allocated + tlTip.deleted).toLocaleString()}</b> files ·{" "}
            {tlTip.allocated.toLocaleString()} allocated ·{" "}
            {tlTip.deleted.toLocaleString()} deleted
          </div>
          <div className="muted small">Click to drill to Timeline</div>
        </div>
      )}

      <div className="overview-grid">
        <section className="ov-card ov-chart-card">
          <h3>
            File types <span className="muted small">top extensions</span>
            <button
              className="icon-btn ov-expand-btn"
              onClick={() => setExtOpen(true)}
              aria-label="Open full file types chart"
              title="Open full chart and explanation"
              disabled={exts.length === 0}
            >
              <svg style={{ width: "0.9375rem", height: "0.9375rem" }} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" aria-hidden="true">
                <rect x="3" y="4" width="18" height="16" rx="2" />
                <path d="M3 9h18M9 9v11" />
              </svg>
            </button>
          </h3>
          {exts.length === 0 ? (
            <div className="muted small pad">No files.</div>
          ) : (
            <div className="donut-solo">
              <div className="donut-box ov-main-donut">{donutGraphic}</div>
            </div>
          )}
        </section>

        <section className="ov-card ov-chart-card">
          <h3>
            Per volume <span className="muted small">files + deleted</span>
            <span className="ov-mini-legend small">
              <span><i className="tl-swatch alloc" /> allocated</span>
              <span><i className="tl-swatch del" /> deleted</span>
            </span>
          </h3>
          {data.per_volume.length === 0 ? (
            <div className="muted small pad">No volumes.</div>
          ) : (
            <div className="pv-chart">
              <div className="pv-yaxis mono small" aria-hidden="true">
                <span>{volMax.toLocaleString()}</span>
                <span>0</span>
              </div>
              <div className="tl-scroll">
                <div
                  className="pv-plot"
                  style={{ gridTemplateColumns: `repeat(${data.per_volume.length}, minmax(5.25rem, 1fr))` }}
                  role="img"
                  aria-label="Per-volume file histogram"
                >
                  {data.per_volume.map((v) => {
                    const total = v.files + v.deleted;
                    const h = total > 0 ? Math.max(3, (total / volMax) * 100) : 0;
                    return (
                      <div
                        key={v.volume_id}
                        className="pv-col"
                        title={`src${v.source_id}: ${v.source_path} — ${v.files.toLocaleString()} files${v.deleted ? `, ${v.deleted.toLocaleString()} deleted` : ""}, ${fmtSize(v.bytes)}${v.luks_locked ? " (LUKS locked)" : ""}`}
                      >
                        <div className="pv-bar-area">
                          {total === 0 ? (
                            <div className="pv-zero">0</div>
                          ) : (
                            <div className="pv-bar" style={{ height: `${h}%` }}>
                              <div
                                className="pv-seg alloc"
                                style={{ height: `${(v.files / total) * 100}%` }}
                              />
                              {v.deleted > 0 && (
                                <div
                                  className="pv-seg del"
                                  style={{ height: `${(v.deleted / total) * 100}%` }}
                                />
                              )}
                            </div>
                          )}
                        </div>
                        <div className="pv-tick">
                          <span className="pv-tick-main mono">#{v.volume_id} {v.fs_type}</span>
                          <span className="pv-tick-sub mono">
                            {v.files.toLocaleString()}{v.deleted ? ` +${v.deleted.toLocaleString()}` : ""}
                          </span>
                          <span className="pv-tick-sub mono">
                            {v.luks_locked ? "locked" : fmtSize(v.bytes)}
                          </span>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          )}
        </section>

        <section className="ov-card ov-chart-card">
          <h3>Largest files <span className="muted small">top 10</span></h3>
          {data.top_largest.length === 0 ? (
            <div className="muted small pad">No files.</div>
          ) : (
            <div className="ov-list">
              {data.top_largest.map((f) => (
                <button key={f.node_id} className="ov-item" onClick={() => onOpen(fileNode(f))} title={f.path}>
                  <span className="path-text mono">{f.path}</span>
                  <span className="muted small">{fmtSize(f.size)}</span>
                </button>
              ))}
            </div>
          )}
        </section>

        <section className="ov-card">
          <h3>Recently modified</h3>
          {data.recent.length === 0 ? (
            <div className="muted small pad">No dated files.</div>
          ) : (
            <div className="ov-list">
              {data.recent.map((f) => (
                <button key={f.node_id} className="ov-item" onClick={() => onOpen(fileNode(f))} title={f.path}>
                  <span className="path-text mono">{f.path}</span>
                  <span className="muted small">{fmtTime(f.mtime)}</span>
                </button>
              ))}
            </div>
          )}
        </section>

        <section className="ov-card">
          <h3>
            Tags <span className="muted small">{data.tag_count}</span>
            <button className="btn small ov-head-btn" onClick={() => onGoto("annotations", "tags")}>Open Tags</button>
          </h3>
          {data.tags_by_label.length > 0 && (
            <div className="ov-chips">
              {data.tags_by_label.slice(0, 12).map((t) => (
                <button key={t.name} className="chip clickable" onClick={() => onGoto("annotations", "tags")}>{t.name} · {t.count}</button>
              ))}
            </div>
          )}
          {data.tags_recent.length === 0 ? (
            <div className="muted small pad">No tags yet.</div>
          ) : (
            <div className="ov-list">
              {data.tags_recent.map((t) => (
                <button
                  key={t.id}
                  className="ov-item"
                  onClick={() =>
                    onOpen({
                      id: t.node_id,
                      inode: 0,
                      name: t.name,
                      path: t.path,
                      kind: 1,
                      size: 0,
                      mode: 0,
                      uid: 0,
                      gid: 0,
                      mtime: 0,
                      deleted: t.deleted,
                      volume_id: t.volume_id,
                      source_id: t.source_id,
                    })
                  }
                  title={t.path}
                >
                  <span className="chip">{t.label}</span>
                  <span className="path-text mono">{t.path}</span>
                </button>
              ))}
            </div>
          )}
        </section>

        <section className="ov-card">
          <h3>
            Analyst notes <span className="muted small">{data.note_count}</span>
            <button className="btn small ov-head-btn" onClick={() => onGoto("annotations", "notes")}>Open Notes</button>
          </h3>
          {data.notes.length === 0 ? (
            <div className="muted small pad">No notes yet. Add a note from the preview inspector.</div>
          ) : (
            <div className="ov-list">
              {data.notes.map((n) => (
                <button
                  key={n.id}
                  className="ov-item"
                  onClick={() =>
                    onOpen({
                      id: n.node_id,
                      inode: 0,
                      name: n.name,
                      path: n.path,
                      kind: 1,
                      size: 0,
                      mode: 0,
                      uid: 0,
                      gid: 0,
                      mtime: 0,
                      deleted: n.deleted,
                      volume_id: n.volume_id,
                      source_id: n.source_id,
                    })
                  }
                  title={n.path}
                >
                  <span className="mono small path-text">{n.path}</span>
                  <span className="small">{n.body}</span>
                </button>
              ))}
            </div>
          )}
        </section>
      </div>

      {extOpen && (
        <div
          className="modal-backdrop"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setExtOpen(false);
          }}
        >
          <div
            className="modal filetypes-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="filetypes-modal-title"
          >
            <div className="modal-head">
              <h3 id="filetypes-modal-title">File types — full chart</h3>
              <div className="spacer" />
              <button className="btn small" onClick={() => setExtOpen(false)}>
                Close
              </button>
            </div>
            <div className="filetypes-body">
              <div className="filetypes-scope small">
                <span className="muted">Scope:</span>{" "}
                <span className="mono">{scopeLabel}</span>{" "}
                <span className="muted">· {data.files.toLocaleString()} files across {data.volumes} volume{data.volumes === 1 ? "" : "s"}</span>
              </div>
              {exts.length === 0 ? (
                <div className="muted small pad">No files.</div>
              ) : (
                <div className="filetypes-top">
                  <div className="donut-box filetypes-donut">{donutGraphic}</div>
                  <div className="donut-legend filetypes-legend">
                    {donutSegs.map((seg) => (
                      <div
                        key={seg.name}
                        className="donut-row"
                        title={`${seg.name}: ${seg.count.toLocaleString()} files`}
                      >
                        <i style={{ background: seg.color }} />
                        <span className="mono donut-name">{seg.name}</span>
                        <span className="muted donut-pct">{seg.pct.toFixed(1)}%</span>
                        <span className="mono donut-count">{seg.count.toLocaleString()}</span>
                      </div>
                    ))}
                  </div>
                </div>
              )}
              <div className="filetypes-explain">
                <p>
                  File types are grouped by the lowercase extension of each file name in the current
                  overview scope.
                </p>
                <p>
                  The top 8 extensions are shown individually; all remaining extensions are combined
                  into <b className="mono">other</b>. Files with no extension are counted as{" "}
                  <b className="mono">(none)</b>. Percentages and the center total are based on all{" "}
                  {data.files.toLocaleString()} indexed files.
                </p>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

// ---------------- Artifacts (M9 + M10 Deleted + M11 Carved) ----------------

export const ArtifactsView = memo(function ArtifactsView({
  initialKind = "email",
  kind: kindProp,
  onKindChange,
  sources,
  dataVersion,
  onOpen,
  seeInMain,
  openMenu,
  onDownload,
  onError,
  onCarvedOpen,
  onExportCarved,
  selected,
  kbdActive,
  autoOpen,
}: {
  initialKind?: "email" | "web" | "deleted";
  kind?: "email" | "web" | "deleted";
  onKindChange?: (k: "email" | "web" | "deleted") => void;
  sources: Source[];
  dataVersion: string;
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  onDownload: (n: Node) => void;
  onError: (msg: string) => void;
  onCarvedOpen: (f: CarvedFile) => void;
  onExportCarved: (f: CarvedFile) => void;
  selected: { node: Node; volumeId: number } | null;
  kbdActive: boolean;
  autoOpen: boolean;
}) {
  const [innerKind, setInnerKind] = useState<"email" | "web" | "deleted">(initialKind);
  const kind = kindProp ?? innerKind;
  const artScrollRef = useRef<((i: number) => void) | null>(null);
  const delTableScrollRef = useRef<((i: number) => void) | null>(null);
  const carvedScrollRef = useRef<((i: number) => void) | null>(null);
  const delScrollerRef = useRef<HTMLDivElement>(null);
  const setKind = (k: "email" | "web" | "deleted") => {
    setInnerKind(k);
    onKindChange?.(k);
  };
  const [seg, setSeg] = useState<"history" | "downloads" | "bookmarks" | "search">("history");
  const [email, setEmail] = useState<EmailScan | null>(null);
  const [web, setWeb] = useState<WebScan | null>(null);
  const [busy, setBusy] = useState(false);

  const [deleted, setDeleted] = useState<DeletedFilesResult | null>(null);
  const [delLoading, setDelLoading] = useState(false);
  const [delErr, setDelErr] = useState<string | null>(null);
  const [delQ, setDelQ] = useState("");
  const [delSource, setDelSource] = useState<number | null>(null);
  const [delSeq, setDelSeq] = useState(0);
  const delReq = useRef(0);

  const [carved, setCarved] = useState<CarvedResult | null>(null);
  const [carveBusy, setCarveBusy] = useState(false);
  const [carveErr, setCarveErr] = useState<string | null>(null);

  const load = async (k: "email" | "web") => {
    setBusy(true);
    try {
      if (k === "email") setEmail(await api<EmailScan>("/api/artifacts/email", { timeoutMs: 0 }));
      else setWeb(await api<WebScan>("/api/artifacts/web", { timeoutMs: 0 }));
    } catch (e) {
      onError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (kind === "email" && !email) void load("email");
    if (kind === "web" && !web) void load("web");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [kind]);

  // Delete list (M10): reads node.deleted=1 from the case index, with text
  // and source filters. Never recovers or writes anything.
  useEffect(() => {
    if (kind !== "deleted") return;
    const id = ++delReq.current;
    const t = setTimeout(async () => {
      setDelLoading(true);
      setDelErr(null);
      try {
        const params = new URLSearchParams({ limit: "1000" });
        const q = delQ.trim();
        if (q) params.set("q", q);
        if (delSource != null) params.set("source_id", String(delSource));
        const r = await api<DeletedFilesResult>(`/api/artifacts/deleted?${params.toString()}`);
        if (id === delReq.current) setDeleted(r);
      } catch (e) {
        if (id === delReq.current) setDelErr(String(e).replace(/^Error:\s*/, ""));
      } finally {
        if (id === delReq.current) setDelLoading(false);
      }
    }, delQ.trim() ? 220 : 0);
    return () => {
      clearTimeout(t);
    };
  }, [kind, delQ, delSource, dataVersion, delSeq]);

  useEffect(() => {
    if (delSource != null && !sources.some((s) => s.id === delSource)) setDelSource(null);
  }, [sources, delSource]);

  // Carved results are tied to the indexed volumes; drop them when data changes.
  useEffect(() => {
    setCarved(null);
    setCarveErr(null);
  }, [dataVersion]);

  const runCarve = async () => {
    setCarveBusy(true);
    setCarveErr(null);
    try {
      const r = await api<CarvedResult>("/api/artifacts/carved", {
        method: "POST",
        body: JSON.stringify({ max_files: 500 }),
      });
      setCarved(r);
    } catch (e) {
      setCarveErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setCarveBusy(false);
    }
  };

  const scannableVolumes = sources.reduce(
    (n, s) =>
      n +
      (s.state === "ready"
        ? s.volumes.filter((v) => !v.luks_locked && v.fs_type !== "luks" && v.fs_type !== "unknown")
            .length
        : 0),
    0
  );
  const canCarve = scannableVolumes > 0;

  const mkNode = (source_id: number, volume_id: number, path: string, node_id: number, size = 0): Node => ({
    id: node_id,
    inode: 0,
    name: path.split("/").pop() || path,
    path,
    kind: 1,
    size,
    mode: 0,
    uid: 0,
    gid: 0,
    mtime: 0,
    deleted: false,
    volume_id,
    source_id,
  });

  const deletedNode = (d: DeletedFile): Node => ({
    id: d.node_id,
    inode: d.inode,
    name: d.name,
    path: d.path,
    kind: d.kind,
    size: d.size,
    mode: d.mode,
    uid: d.uid,
    gid: d.gid,
    atime: d.atime,
    mtime: d.mtime,
    ctime: d.ctime,
    crtime: d.crtime,
    deleted: true,
    volume_id: d.volume_id,
    source_id: d.source_id,
  });

  const rescan = () => {
    if (kind === "email") void load("email");
    else if (kind === "web") void load("web");
    else setDelSeq((v) => v + 1);
  };

  const counts = {
    email: email?.messages.length ?? 0,
    history: web?.history.length ?? 0,
    downloads: web?.downloads.length ?? 0,
    bookmarks: web?.bookmarks.length ?? 0,
    search: web?.search.length ?? 0,
  };

  // M15.2: flat keyboard-navigation list for the active artifact table.
  const navActions: (() => void)[] = [];
  const navTargets: (Node | null)[] = [];
  const pushNav = (target: Node | null, fn: () => void) => {
    navTargets.push(target);
    navActions.push(fn);
  };
  let deletedNavCount = 0;
  if (kind === "email" && email) {
    for (const m of email.messages) {
      const n = mkNode(m.source_id, m.volume_id, m.path, m.node_id, m.size);
      pushNav(n, () => onOpen(n));
    }
  } else if (kind === "web" && web) {
    if (seg === "history") {
      for (const h of web.history) {
        const n = mkNode(h.source_id, h.volume_id, h.path, h.node_id);
        pushNav(n, () => onOpen(n));
      }
    } else if (seg === "downloads") {
      for (const d of web.downloads) {
        const n = mkNode(d.source_id, d.volume_id, d.path, d.node_id);
        pushNav(n, () => onOpen(n));
      }
    } else if (seg === "bookmarks") {
      for (const b of web.bookmarks) {
        const n = mkNode(b.source_id, b.volume_id, b.path, b.node_id);
        pushNav(n, () => onOpen(n));
      }
    } else if (seg === "search") {
      for (const s of web.search) {
        const n = mkNode(s.source_id, s.volume_id, s.path, s.node_id);
        pushNav(n, () => onOpen(n));
      }
    }
  } else if (kind === "deleted") {
    if (deleted) {
      for (const d of deleted.files) {
        const n = deletedNode(d);
        pushNav(n, () => onOpen(n));
      }
    }
    deletedNavCount = navActions.length;
    if (carved) {
      for (const f of carved.files) pushNav(null, () => onCarvedOpen(f));
    }
  }
  const selectedIndex = selected
    ? navTargets.findIndex(
        (t) => !!t && matchesSelected(selected, t.volume_id, t.id, t.path)
      )
    : -1;
  const { cursor, setCursor } = useListNav(kbdActive, navActions.length, {
    onActivate: (i) => navActions[i]?.(),
    scrollTo: (i) => {
      if (kind === "deleted") {
        if (i < deletedNavCount) delTableScrollRef.current?.(i);
        else carvedScrollRef.current?.(i - deletedNavCount);
      } else {
        artScrollRef.current?.(i);
      }
    },
    selectedIndex,
    selectedItemMatches: (i) => {
      const t = navTargets[i];
      return !!t && matchesSelected(selected, t.volume_id, t.id, t.path);
    },
    resetKey: kind === "web" ? `web:${seg}` : kind,
    autoOpen,
  });

  return (
    <div className="artifacts-wrap" data-scope="artifacts" onContextMenu={(e) => openMenu(e)}>
      <div className="triage-toolbar">
        <div className="subtabs" role="tablist" aria-label="Artifacts categories">
          <button className={"subtab" + (kind === "email" ? " active" : "")} onClick={() => setKind("email")}>
            Email <span className="count">{email ? counts.email : "…"}</span>
          </button>
          <button className={"subtab" + (kind === "web" ? " active" : "")} onClick={() => setKind("web")}>
            Web <span className="count">{web ? counts.history + counts.downloads + counts.bookmarks + counts.search : "…"}</span>
          </button>
          <button className={"subtab" + (kind === "deleted" ? " active" : "")} onClick={() => setKind("deleted")}>
            Deleted <span className="count">{deleted ? deleted.total : "…"}</span>
          </button>
        </div>
        <div className="spacer" />
        {kind === "deleted" && canCarve && (
          <button
            className="btn small btn-primary"
            onClick={() => void runCarve()}
            disabled={carveBusy}
            title="Scan readable volumes for JPEG, PNG, PDF, and ZIP signatures (native Rust)"
          >
            {carveBusy ? "Carving…" : "Carve"}
          </button>
        )}
        <button
          className="btn small"
          onClick={rescan}
          disabled={busy || (kind === "deleted" && delLoading)}
        >
          {busy || (kind === "deleted" && delLoading) ? "Scanning…" : "Rescan"}
        </button>
      </div>

      {kind === "email" && (
        <>
          <div className="artifact-meta muted small">
            {busy && !email ? "Scanning email files…" : null}
            {email && `${email.files_scanned} files scanned · ${email.messages.length} messages${email.truncated ? " · truncated" : ""}`}
            {email?.notes.map((n, i) => <div key={i} className="note">{n}</div>)}
          </div>
          {email && email.messages.length === 0 && (
            <div className="muted pad">No EML/MBOX messages were found in this case. PST/OST is not supported.</div>
          )}
          {email && email.messages.length > 0 && (
            <VirtualTable
              count={email.messages.length}
              colSpan={6}
              rowHeight={34}
              className="artifacts-tbl"
              registerScrollRef={artScrollRef}
              cursor={cursor}
              colgroup={
                <colgroup>
                  <col className="col-time" />
                  <col className="col-from" />
                  <col className="col-to" />
                  <col />
                  <col className="col-att" />
                  <col className="col-srcfile" />
                </colgroup>
              }
              head={
                <tr>
                  <th>Date</th>
                  <th>From</th>
                  <th>To</th>
                  <th>Subject</th>
                  <th>Attachments</th>
                  <th>Source / Path</th>
                </tr>
              }
              renderRow={(i, kbd) => {
                const m = email.messages[i];
                const n = mkNode(m.source_id, m.volume_id, m.path, m.node_id, m.size);
                return (
                  <tr
                    key={`${m.node_id}-${i}-${m.index}`}
                    className={"row" + (kbd ? " kbd-sel" : "")}
                    {...rowProps(() => {
                      setCursor(i);
                      onOpen(n);
                    })}
                    onContextMenu={(e) =>
                      openMenu(e, {
                        copyName: m.path.split("/").pop() || m.path,
                        copyPath: m.path,
                        extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
                      })
                    }
                  >
                    <td className="mono nowrap">{m.date || "—"}</td>
                    <td className="mono ellip" title={m.from}>{m.from || "—"}</td>
                    <td className="mono ellip" title={m.to}>{m.to || "—"}</td>
                    <td className="ellip" title={m.subject}>{m.subject || "(no subject)"}</td>
                    <td className="ellip" title={m.attachments.join(", ")}>{m.attachments.length ? m.attachments.join(", ") : "—"}</td>
                    <td className="mono ellip" title={m.path}>src{m.source_id}:{m.path}{m.index ? ` #${m.index + 1}` : ""}</td>
                  </tr>
                );
              }}
            />
          )}
        </>
      )}

      {kind === "web" && (
        <>
          <div className="segtabs" role="tablist" aria-label="Web artifact segments">
            {(
              [
                ["history", "History"],
                ["downloads", "Downloads"],
                ["bookmarks", "Bookmarks"],
                ["search", "Search"],
              ] as ["history" | "downloads" | "bookmarks" | "search", string][]
            ).map(([id, label]) => (
              <button key={id} className={"subtab" + (seg === id ? " active" : "")} onClick={() => setSeg(id)}>
                {label} <span className="count">{web ? counts[id] : "…"}</span>
              </button>
            ))}
          </div>
          <div className="artifact-meta muted small">
            {busy && !web ? "Scanning browser databases…" : null}
            {web && `${web.files_scanned} browser files scanned${web.truncated ? " · truncated" : ""}`}
            {web?.notes.map((n, i) => <div key={i} className="note">{n}</div>)}
          </div>
          {web && seg === "history" && (
            web.history.length === 0 ? <div className="muted pad">No browser history found.</div> : (
              <VirtualTable
                count={web.history.length}
                colSpan={5}
                rowHeight={34}
                className="artifacts-tbl"
                registerScrollRef={artScrollRef}
                cursor={cursor}
                head={<tr><th>Time</th><th>URL</th><th>Title</th><th>Host</th><th className="num">Visits</th></tr>}
                renderRow={(i, kbd) => {
                  const h = web.history[i];
                  const n = mkNode(h.source_id, h.volume_id, h.path, h.node_id);
                  return (
                    <tr
                      key={`${h.node_id}-${i}`}
                      className={"row" + (kbd ? " kbd-sel" : "")}
                      {...rowProps(() => {
                        setCursor(i);
                        onOpen(n);
                      })}
                      onContextMenu={(e) =>
                        openMenu(e, {
                          copyName: n.name,
                          copyPath: n.path,
                          extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
                        })
                      }
                    >
                      <td className="mono nowrap">{fmtTime(h.time)}</td>
                      <td className="mono ellip" title={h.url}>{h.url}</td>
                      <td className="ellip" title={h.title}>{h.title || "—"}</td>
                      <td className="mono">{h.host}{h.ip_literal && <span className="reason-chip warn">IP</span>}</td>
                      <td className="num mono">{h.visit_count}</td>
                    </tr>
                  );
                }}
              />
            )
          )}
          {web && seg === "downloads" && (
            web.downloads.length === 0 ? <div className="muted pad">No downloads found.</div> : (
              <VirtualTable
                count={web.downloads.length}
                colSpan={5}
                rowHeight={34}
                className="artifacts-tbl"
                registerScrollRef={artScrollRef}
                cursor={cursor}
                head={<tr><th>Time</th><th>URL</th><th>Target path</th><th className="num">Size</th><th>State</th></tr>}
                renderRow={(i, kbd) => {
                  const d = web.downloads[i];
                  const n = mkNode(d.source_id, d.volume_id, d.path, d.node_id);
                  return (
                    <tr
                      key={`${d.node_id}-${i}`}
                      className={"row" + (kbd ? " kbd-sel" : "")}
                      {...rowProps(() => {
                        setCursor(i);
                        onOpen(n);
                      })}
                      onContextMenu={(e) =>
                        openMenu(e, {
                          copyName: n.name,
                          copyPath: n.path,
                          extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
                        })
                      }
                    >
                      <td className="mono nowrap">{fmtTime(d.time)}</td>
                      <td className="mono ellip" title={d.url}>{d.url}</td>
                      <td className="mono ellip" title={d.target_path}>{d.target_path || "—"}</td>
                      <td className="num mono">{d.total_bytes ? fmtSize(d.total_bytes) : "—"}</td>
                      <td>{d.state}</td>
                    </tr>
                  );
                }}
              />
            )
          )}
          {web && seg === "bookmarks" && (
            web.bookmarks.length === 0 ? <div className="muted pad">No bookmarks found.</div> : (
              <VirtualTable
                count={web.bookmarks.length}
                colSpan={4}
                rowHeight={34}
                className="artifacts-tbl"
                registerScrollRef={artScrollRef}
                cursor={cursor}
                head={<tr><th>Title</th><th>URL</th><th>Host</th><th>Folder</th></tr>}
                renderRow={(i, kbd) => {
                  const b = web.bookmarks[i];
                  const n = mkNode(b.source_id, b.volume_id, b.path, b.node_id);
                  return (
                    <tr
                      key={`${b.node_id}-${i}`}
                      className={"row" + (kbd ? " kbd-sel" : "")}
                      {...rowProps(() => {
                        setCursor(i);
                        onOpen(n);
                      })}
                      onContextMenu={(e) =>
                        openMenu(e, {
                          copyName: n.name,
                          copyPath: n.path,
                          extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
                        })
                      }
                    >
                      <td className="ellip" title={b.title}>{b.title || "—"}</td>
                      <td className="mono ellip" title={b.url}>{b.url}</td>
                      <td className="mono">{b.host}{b.ip_literal && <span className="reason-chip warn">IP</span>}</td>
                      <td>{b.folder || "—"}</td>
                    </tr>
                  );
                }}
              />
            )
          )}
          {web && seg === "search" && (
            web.search.length === 0 ? <div className="muted pad">No search queries found.</div> : (
              <VirtualTable
                count={web.search.length}
                colSpan={4}
                rowHeight={34}
                className="artifacts-tbl"
                registerScrollRef={artScrollRef}
                cursor={cursor}
                head={<tr><th>Time</th><th>Engine</th><th>Query</th><th>URL</th></tr>}
                renderRow={(i, kbd) => {
                  const s = web.search[i];
                  const n = mkNode(s.source_id, s.volume_id, s.path, s.node_id);
                  return (
                    <tr
                      key={`${s.node_id}-${i}`}
                      className={"row" + (kbd ? " kbd-sel" : "")}
                      {...rowProps(() => {
                        setCursor(i);
                        onOpen(n);
                      })}
                      onContextMenu={(e) =>
                        openMenu(e, {
                          copyName: n.name,
                          copyPath: n.path,
                          extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
                        })
                      }
                    >
                      <td className="mono nowrap">{fmtTime(s.time)}</td>
                      <td>{s.engine || "—"}</td>
                      <td className="ellip" title={s.query}>{s.query}</td>
                      <td className="mono ellip" title={s.url}>{s.url}</td>
                    </tr>
                  );
                }}
              />
            )
          )}
        </>
      )}

      {kind === "deleted" && (
        <div className="deleted-wrap" ref={delScrollerRef}>
          <div className="deleted-toolbar">
            <input
              className="input ann-search"
              placeholder="Filter deleted files…"
              aria-label="Filter deleted files"
              value={delQ}
              onChange={(e) => setDelQ(e.target.value)}
            />
            <label className="chk">
              Source
              <Dropdown
                className="mini-dropdown"
                value={delSource == null ? "" : String(delSource)}
                ariaLabel="Filter deleted files by source"
                options={[
                  { value: "", label: "All sources" },
                  ...sources.map((s) => ({
                    value: String(s.id),
                    label: `#${s.id} ${s.path.split("/").pop() || s.path}`,
                  })),
                ]}
                onChange={(v) => setDelSource(v ? Number(v) : null)}
              />
            </label>
            <span className="muted small">
              {delLoading
                ? "Loading…"
                : deleted
                  ? `${deleted.files.length} of ${deleted.total} deleted file${deleted.total === 1 ? "" : "s"}`
                  : ""}
            </span>
          </div>
          {delErr && <div className="muted pad err">{delErr}</div>}
          {delLoading && !deleted && <div className="muted pad">Loading deleted files…</div>}
          {deleted && deleted.files.length === 0 && (
            <div className="muted pad">
              {delQ.trim() || delSource != null
                ? "No deleted files match the filter."
                : "No deleted files were indexed in this case."}
            </div>
          )}
          {deleted && deleted.files.length > 0 && (
            <VirtualTable
              count={deleted.files.length}
              colSpan={5}
              rowHeight={34}
              className="artifacts-tbl deleted-tbl"
              scrollerRef={delScrollerRef}
              registerScrollRef={delTableScrollRef}
              cursor={cursor}
              navBase={0}
              wrapProps={{ "data-scope": "deleted", onContextMenu: (e) => openMenu(e) }}
              colgroup={
                <colgroup>
                  <col className="col-time" />
                  <col />
                  <col className="col-size" />
                  <col className="col-srcfile" />
                  <col className="col-src" />
                </colgroup>
              }
              head={
                <tr>
                  <th>Modified</th>
                  <th>Path</th>
                  <th className="num">Size</th>
                  <th>Volume</th>
                  <th>Source</th>
                </tr>
              }
              renderRow={(i, kbd) => {
                const d = deleted.files[i];
                const n = deletedNode(d);
                return (
                  <tr
                    key={`${d.volume_id}-${d.node_id}-${i}`}
                    className={"row deleted" + (kbd ? " kbd-sel" : "")}
                    {...rowProps(() => {
                      setCursor(i);
                      onOpen(n);
                    })}
                    onContextMenu={(e) =>
                      openMenu(e, {
                        copyPath: d.path,
                        extra: [downloadItem(n, onDownload), seeInMainItem(n, seeInMain)],
                      })
                    }
                  >
                    <td className="mono nowrap" title={fmtTimeFull(d.mtime)}>{fmtTime(d.mtime)}</td>
                    <td className="namecell">
                      <div className="name-line">
                        <FileIcon />
                        <span className="path-text" title={d.path}>{d.path}</span>
                        <span className="tag-del">deleted</span>
                      </div>
                    </td>
                    <td className="num">{fmtSize(d.size)}</td>
                    <td className="mono ellip">
                      #{d.volume_id} {d.fs_type ?? ""}
                      {d.volume_label ? ` · ${d.volume_label}` : ""}
                    </td>
                    <td className="mono">#{d.source_id}</td>
                  </tr>
                );
              }}
            />
          )}

          <section className="carved-sec" data-scope="carved-list" onContextMenu={(e) => openMenu(e)}>
            <div className="carved-head">
              <h3>
                Carved files{" "}
                {carved && <span className="muted small">({carved.files.length})</span>}
              </h3>
              <div className="spacer" />
              {carved && (
                <span className="muted small">
                  {carved.volumes_scanned} volume{carved.volumes_scanned === 1 ? "" : "s"} scanned ·{" "}
                  {fmtSize(carved.scanned_bytes)} scanned · {fmtSize(carved.total_bytes)} carved ·{" "}
                  {carved.elapsed_ms} ms{carved.truncated ? " · truncated" : ""}
                </span>
              )}
            </div>
            {carveBusy && (
              <div className="muted pad">Carving readable volumes for JPEG, PNG, PDF, and ZIP signatures…</div>
            )}
            {carveErr && <div className="muted pad err">{carveErr}</div>}
            {!carved && !carveBusy && !carveErr && (
              <div className="muted small pad">
                {canCarve
                  ? "No carve run yet. Click Carve to scan readable volumes for JPEG, PNG, PDF, and ZIP signatures."
                  : "No readable volume is available to scan."}
              </div>
            )}
            {carved && carved.notes.length > 0 && (
              <div className="artifact-meta muted small">
                {carved.notes.map((n, i) => (
                  <div key={i} className="note">{n}</div>
                ))}
              </div>
            )}
            {carved && carved.files.length === 0 && <div className="muted pad">No carved files found.</div>}
            {carved && carved.files.length > 0 && (
              <VirtualTable
                count={carved.files.length}
                colSpan={4}
                rowHeight={34}
                className="artifacts-tbl carved-tbl"
                scrollerRef={delScrollerRef}
                registerScrollRef={carvedScrollRef}
                cursor={cursor}
                navBase={deletedNavCount}
                colgroup={
                  <colgroup>
                    <col className="col-kind" />
                    <col className="col-off" />
                    <col className="col-size" />
                    <col className="col-srcfile" />
                  </colgroup>
                }
                head={
                  <tr>
                    <th>Type</th>
                    <th className="num">Offset</th>
                    <th className="num">Size</th>
                    <th>Volume / Source</th>
                  </tr>
                }
                renderRow={(i, kbd) => {
                  const f = carved.files[i];
                  return (
                    <tr
                      key={`${f.volume_id}-${f.offset}-${f.kind}-${i}`}
                      className={"row carved-row" + (kbd ? " kbd-sel" : "")}
                      {...rowProps(() => {
                        setCursor(deletedNavCount + i);
                        onCarvedOpen(f);
                      })}
                      onContextMenu={(e) =>
                        openMenu(e, {
                          copyText: `carved ${f.kind} offset=0x${f.offset.toString(16)} size=${f.size} volume=#${f.volume_id}`,
                          extra: [
                            { label: "Export…", onClick: () => onExportCarved(f) },
                          ],
                        })
                      }
                    >
                      <td>
                        <span className="reason-chip carved-chip">carved</span>{" "}
                        <span className="mono small">{f.kind}</span>
                      </td>
                      <td className="num mono">0x{f.offset.toString(16)}</td>
                      <td className="num mono">{fmtSize(f.size)}</td>
                      <td className="mono ellip">vol #{f.volume_id} · src #{f.source_id}</td>
                    </tr>
                  );
                }}
              />
            )}
          </section>
        </div>
      )}
    </div>
  );
});

// ---------------- M11 Carved preview (right panel) ----------------

export function CarvedPreview({
  file,
  onClose,
  openMenu,
  onExport,
}: {
  file: CarvedFile;
  onClose: () => void;
  openMenu: OpenMenu;
  onExport: () => void;
}) {
  const [info, setInfo] = useState<CarvedInfo | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancel = false;
    setLoading(true);
    setErr(null);
    setInfo(null);
    const params = new URLSearchParams({
      volume_id: String(file.volume_id),
      offset: String(file.offset),
      size: String(file.size),
      kind: file.ext,
    });
    api<CarvedInfo>(`/api/artifacts/carved/info?${params.toString()}`)
      .then((r) => {
        if (!cancel) setInfo(r);
      })
      .catch((e) => {
        if (!cancel) setErr(String(e).replace(/^Error:\s*/, ""));
      })
      .finally(() => {
        if (!cancel) setLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [file.volume_id, file.offset, file.size, file.ext]);

  const raw = carvedRawUrl(file.volume_id, file.offset, file.size, file.ext);
  const name = `carved_${file.offset.toString(16)}.${file.ext}`;

  return (
    <div className="pv carved-preview" data-scope="carved-preview">
      <div className="pv-head">
        <div className="pv-title">
          <div className="pv-name">
            <FileIcon />
            <span title={name}>{name}</span>
          </div>
          <div className="pv-path mono">
            volume #{file.volume_id} · offset 0x{file.offset.toString(16)} · {fmtSize(file.size)}
          </div>
        </div>
        <div className="pv-head-tags">
          <span className="pv-badge warn">carved</span>
        </div>
        <button className="icon-btn pv-close" onClick={onClose} aria-label="Close preview" title="Close preview">
          ×
        </button>
      </div>

      <div
        className="pv-meta grouped"
        data-scope="carved-meta"
        onContextMenu={(e) =>
          openMenu(e, {
            copyText: [
              `Type: ${info?.file_type ?? file.kind}`,
              `MIME: ${info?.mime ?? ""}`,
              `Offset: 0x${file.offset.toString(16)} (${file.offset})`,
              `Size: ${file.size}`,
              `Volume: #${file.volume_id}`,
              `Source: #${file.source_id}`,
            ].join("\n"),
          })
        }
      >
        <div className="pv-group">
          <div className="pv-group-title">Carved item</div>
          <div className="pv-grid three">
            <div>
              <label>Type</label>
              <span>{info?.file_type ?? file.kind}</span>
            </div>
            <div>
              <label>MIME</label>
              <span className="mono" title={info?.mime ?? ""}>{info?.mime ?? "…"}</span>
            </div>
            <div>
              <label>Size</label>
              <span className="mono">{fmtSize(file.size)}</span>
            </div>
            <div>
              <label>Offset</label>
              <span className="mono">0x{file.offset.toString(16)}</span>
            </div>
            <div>
              <label>Volume</label>
              <span className="mono">#{file.volume_id}</span>
            </div>
            <div>
              <label>Source</label>
              <span className="mono">#{file.source_id}</span>
            </div>
          </div>
        </div>
        <div className="pv-group">
          <div className="pv-group-title">Export</div>
          <div className="pv-hash-row">
            <span className="muted small">
              Read on demand from the logical volume at this offset. The evidence is read-only.
            </span>
            <button className="btn small" onClick={onExport} title="Export this carved file to a host folder">
              Export…
            </button>
          </div>
        </div>
      </div>

      <div className="pv-main">
        <div className="tabs" role="tablist" aria-label="Carved preview">
          <span className="tab active">Preview</span>
        </div>
        <div className="pv-body">
          <div
            className="pv-scope carved-body"
            data-scope="carved-body"
            onContextMenu={(e) => openMenu(e)}
          >
            {loading && <div className="muted pad">Reading carved file…</div>}
            {err && <div className="muted pad err">{err}</div>}
            {info && info.mode === "image" && (
              <div className="image-view">
                <div className="viewer-toolbar">
                  <span className="muted small">
                    {info.file_type} · {fmtSize(info.size)} · offset 0x{info.offset.toString(16)}
                  </span>
                </div>
                <div className="image-stage">
                  <img
                    className="image-preview"
                    src={raw}
                    alt={`carved ${info.kind}`}
                    style={{ maxWidth: "100%", maxHeight: "100%" }}
                  />
                </div>
              </div>
            )}
            {info && info.mode === "pdf" && (
              <iframe className="doc-pdf" title="Carved PDF preview" src={raw} />
            )}
            {info && info.mode === "text" && <pre className="textview">{info.text ?? ""}</pre>}
            {info && info.mode === "binary" && (
              <>
                <div className="viewer-toolbar">
                  <span className="muted small">
                    {info.file_type} · hex preview{info.truncated ? " (truncated)" : ""}
                  </span>
                </div>
                <HexDump bytes={b64ToBytes(info.data_base64)} />
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
