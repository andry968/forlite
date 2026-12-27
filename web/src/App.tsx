import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  rawUrl,
  token,
  type CarvedFile,
  type CaseState,
  type Content,
  type GrepResult,
  type Node as ApiNode,
  type Note,
  type Overview,
  type Source,
  type Tag,
  type TimelineCluster,
  type TimelineEvent,
  type TreeResult,
  type TriageReport,
} from "./api";
import { BrowseDialog } from "./BrowseDialog";
import { silentUpdateNotice, type UpdateNotice } from "./desktop";
import { HelpView, type HelpKind } from "./Help";
import { Landing } from "./Landing";
import { McpView } from "./McpDialog";
import { Preview, type PreviewApi } from "./Preview";
import {
  AnnotationsView,
  ArtifactsView,
  CarvedPreview,
  GrepSummary,
  GrepView,
  OverviewView,
  RawHitPreview,
  ReportView,
  SearchView,
  TimelineView,
  TriageView,
} from "./Views";
import {
  buildTree,
  ChevronIcon,
  defaultPreviewWidth,
  FileIcon,
  flattenTree,
  fmtSize,
  fmtTime,
  fmtTimeFull,
  FolderIcon,
  KIND_DIR,
  type FlatRow,
  type MenuItem,
  type OpenMenu,
  type TreeBuild,
  type TreeNode,
  u,
  ProgressBar,
} from "./util";

const TREE_ROW_H = u(28);
const TREE_HEAD_H = u(26);
const TREE_MIN = u(460);
// Wide enough for one 16-byte hex row (offset + hex + ascii) without cutting it.
const PREVIEW_MIN = u(580);
const DIVIDER_W = u(6);

type Panel =
  | "main"
  | "overview"
  | "timeline"
  | "artifacts"
  | "annotations"
  | "triage"
  | "report"
  | "mcp"
  | "help"
  | "grep";
type SearchMode = "file" | "content" | "all";
const PANEL_ORDER: Panel[] = [
  "main",
  "overview",
  "timeline",
  "artifacts",
  "annotations",
  "triage",
  "report",
  "mcp",
  "help",
];

export default function App() {
  const [phase, setPhase] = useState<"loading" | "landing" | "workspace">("loading");
  useEffect(() => {
    api<CaseState>("/api/state")
      .then(() => setPhase("workspace"))
      .catch(() => setPhase("landing"));
  }, []);
  if (phase === "loading") return <div className="muted pad">Loading…</div>;
  if (phase === "landing") return <Landing onEnter={() => setPhase("workspace")} />;
  return <Workspace onClosed={() => setPhase("landing")} />;
}

function Workspace({ onClosed }: { onClosed: () => void }) {
  const [st, setSt] = useState<CaseState | null>(null);
  const [sourceId, setSourceId] = useState<number | null>(null);
  const [tree, setTree] = useState<TreeBuild | null>(null);
  const [treeLoading, setTreeLoading] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());
  const [revealId, setRevealId] = useState<number | null>(null);
  const [revealSeq, setRevealSeq] = useState(0);
  const [browseAddOpen, setBrowseAddOpen] = useState(false);
  const [selected, setSelected] = useState<{ node: ApiNode; volumeId: number } | null>(null);
  const [previewOpen, setPreviewOpen] = useState(false);
  const previewApiRef = useRef<PreviewApi | null>(null);
  const pendingPreviewAction = useRef<"notes" | "tags" | "hash" | null>(null);
  const [previewActionSeq, setPreviewActionSeq] = useState(0);
  // Set when the user closes the preview with X or Esc: arrows then only move
  // the cursor until Enter (or a mouse click) opens a file again.
  const [previewDismissed, setPreviewDismissed] = useState(false);
  const [content, setContent] = useState<Content | null>(null);
  const [rawHit, setRawHit] = useState<{
    source_id: number;
    offset: number;
    pattern_text: string;
    context: string;
    work_path: string;
  } | null>(null);

  const [sidebarHidden, setSidebarHidden] = useState<boolean>(
    () => typeof localStorage !== "undefined" && localStorage.getItem("forlite.sidebarHidden") === "1"
  );
  const [previewWidth, setPreviewWidth] = useState<number>(() => {
    const saved = Number(typeof localStorage !== "undefined" ? localStorage.getItem("forlite.previewWidth") : "");
    return Number.isFinite(saved) && saved >= PREVIEW_MIN ? saved : defaultPreviewWidth();
  });
  const [areaW, setAreaW] = useState<number>(() =>
    typeof window === "undefined" ? 1280 : window.innerWidth
  );
  const areaRef = useRef<HTMLDivElement>(null);

  const [query, setQuery] = useState("");
  const [searchMode, setSearchMode] = useState<SearchMode>("file");
  const [searchRes, setSearchRes] = useState<ApiNode[] | null>(null);

  const [panel, setPanel] = useState<Panel>("main");
  const [annKind, setAnnKind] = useState<"tags" | "notes">(() => {
    const saved = typeof localStorage !== "undefined" ? localStorage.getItem("forlite.annKind") : null;
    return saved === "notes" ? "notes" : "tags";
  });
  const [helpKind, setHelpKind] = useState<HelpKind>("about");
  const [updateNotice, setUpdateNotice] = useState<UpdateNotice | null>(null);
  const [timelineKind, setTimelineKind] = useState<"list" | "cluster">("list");
  const [timelineRange, setTimelineRange] = useState<{ from: number; to: number } | null>(null);
  const [timelineCluster, setTimelineCluster] = useState<TimelineCluster | null>(null);
  const [timelineClusterLoading, setTimelineClusterLoading] = useState(false);
  const [timelineClusterErr, setTimelineClusterErr] = useState<string | null>(null);
  const [artKind, setArtKind] = useState<"email" | "web" | "deleted">("email");
  const [carvedHit, setCarvedHit] = useState<CarvedFile | null>(null);
  const [carvedExportReq, setCarvedExportReq] = useState<CarvedFile | null>(null);
  const [carvedDestOpen, setCarvedDestOpen] = useState(false);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [timeline, setTimeline] = useState<TimelineEvent[] | null>(null);
  const [tagsList, setTagsList] = useState<Tag[] | null>(null);
  const [annNotes, setAnnNotes] = useState<Note[] | null>(null);
  const [annNotesLoading, setAnnNotesLoading] = useState(false);
  const [annNotesErr, setAnnNotesErr] = useState<string | null>(null);
  const [annNotesQ, setAnnNotesQ] = useState("");

  const [triageRes, setTriageRes] = useState<TriageReport | null>(null);
  const [triageBusy, setTriageBusy] = useState(false);
  const [triageQuick, setTriageQuick] = useState(false);
  const [triageAll, setTriageAll] = useState(true);

  // M8 overview data (fetched on demand when the Overview tab is open).
  const [overview, setOverview] = useState<Overview | null>(null);
  const [overviewLoading, setOverviewLoading] = useState(false);
  const [overviewErr, setOverviewErr] = useState<string | null>(null);
  const [overviewSeq, setOverviewSeq] = useState(0);
  const [ovSource, setOvSource] = useState<number | null>(null);

  const [notesSeq, setNotesSeq] = useState(0);
  const [caseNote, setCaseNote] = useState("");
  const [caseNoteDraft, setCaseNoteDraft] = useState("");
  const [caseNoteBusy, setCaseNoteBusy] = useState(false);

  const [unlockPass, setUnlockPass] = useState("");
  const [unlocking, setUnlocking] = useState(false);
  const [addPass, setAddPass] = useState("");

  const [grepPattern, setGrepPattern] = useState("");
  const [grepCtf, setGrepCtf] = useState(true);
  const [grepAll, setGrepAll] = useState(true);
  const [grepRes, setGrepRes] = useState<GrepResult | null>(null);
  const [grepBusy, setGrepBusy] = useState(false);

  const [addPath, setAddPath] = useState("");
  const [adding, setAdding] = useState(false);
  const [addProgress, setAddProgress] = useState<{ stage: string; done: number; total: number } | null>(null);
  const [deleteReq, setDeleteReq] = useState<Source | null>(null);
  const [deletingSource, setDeletingSource] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [exportMsg, setExportMsg] = useState<string | null>(null);
  const [exportReq, setExportReq] = useState<{ node: ApiNode; volumeId: number } | null>(null);
  const [destOpen, setDestOpen] = useState(false);
  const [exportLastDir, setExportLastDir] = useState("");

  const [menu, setMenu] = useState<{ x: number; y: number; items: MenuItem[] } | null>(null);
  const activeScopeRef = useRef<HTMLElement | null>(null);
  const dragScopeRef = useRef<HTMLElement | null>(null);
  const clampingSelRef = useRef(false);

  const contentReq = useRef(0);
  const searchReq = useRef(0);

  const refresh = useCallback(
    async (pick?: number) => {
      try {
        const s = await api<CaseState>("/api/state");
        setSt(s);
        setSourceId((prev) => {
          if (pick !== undefined) return pick;
          if (prev !== null && s.sources.some((x) => x.id === prev)) return prev;
          return s.sources[0]?.id ?? null;
        });
      } catch (e) {
        const msg = String(e);
        if (msg.includes("no case is open")) onClosed();
        else setErr(msg);
      }
    },
    [onClosed]
  );

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Silent startup update check: short timeout, failures are ignored.
  useEffect(() => {
    let alive = true;
    void silentUpdateNotice().then((n) => {
      if (alive && n) setUpdateNotice(n);
    });
    return () => {
      alive = false;
    };
  }, []);

  const replaceTagsInContent = (updater: (tags: Tag[]) => Tag[]) => {
    setContent((c) => (c ? { ...c, tags: updater(c.tags) } : c));
  };

  const reloadTagsIfOpen = useCallback(
    async (isOpen: boolean) => {
      if (!isOpen) return;
      try {
        const r = await api<{ tags: Tag[] }>("/api/tags");
        setTagsList(r.tags);
      } catch (e) {
        setErr(String(e));
      }
    },
    []
  );

  // Server-sent events: refresh case state and show export progress.
  useEffect(() => {
    if (!token) return;
    const es = new EventSource(`/api/events?token=${encodeURIComponent(token)}`);
    const onChange = (ev: MessageEvent) => {
      let data: Record<string, unknown> | null = null;
      try {
        data = JSON.parse(ev.data as string) as Record<string, unknown>;
      } catch {
        /* ignore non-JSON events */
      }
      if (data && data.type === "export") {
        if (data.state === "progress") {
          setExportMsg(`Exporting ${data.done}/${data.total}: ${String(data.current)}`);
        } else if (data.state === "done") {
          setExportMsg(
            `Export complete: ${String(data.files)} files (${fmtSize(Number(data.bytes))}) → ${String(data.target)}`
          );
        } else if (data.state === "error") {
          setErr(String(data.error));
        }
        return;
      }
      if (data && data.type === "source") {
        const state = String(data.state ?? "");
        if (state === "progress") {
          setAddProgress({
            stage: String(data.stage ?? "indexing evidence"),
            done: Number(data.done ?? 0),
            total: Number(data.total ?? 0),
          });
        } else if (state === "starting") {
          setAddProgress((p) => p ?? { stage: "starting", done: 0, total: 100 });
        } else if (state === "ready" || state === "error") {
          setAddProgress(null);
          void refresh();
        } else if (state === "removed") {
          void refresh();
        }
        return;
      }
      void refresh();
    };
    es.addEventListener("change", onChange as EventListener);
    return () => {
      es.removeEventListener("change", onChange as EventListener);
      es.close();
    };
  }, [refresh]);

  useEffect(() => {
    try {
      localStorage.setItem("forlite.sidebarHidden", sidebarHidden ? "1" : "0");
    } catch {
      /* ignore */
    }
  }, [sidebarHidden]);

  useEffect(() => {
    try {
      localStorage.setItem("forlite.previewWidth", String(Math.round(previewWidth)));
    } catch {
      /* ignore */
    }
  }, [previewWidth]);

  // Menus close on any outside click / scroll / Escape.
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenu(null);
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("scroll", close, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("scroll", close, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  useEffect(() => {
    if (!deleteReq) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !deletingSource) setDeleteReq(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [deleteReq, deletingSource]);
  // Selection is scoped to the nearest [data-scope] ancestor. A drag that starts
  // inside a scope is clamped to that scope; drags from chrome create no text
  // selection (CSS user-select: none on chrome).
  const scopeOfNode = (node: Node | null): HTMLElement | null => {
    const el = node instanceof HTMLElement ? node : node?.parentElement ?? null;
    return (el?.closest("[data-scope]") as HTMLElement | null) ?? null;
  };
  const isFieldEl = (t: EventTarget | null): boolean =>
    t instanceof HTMLElement &&
    (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable);

  // Esc while typing in any field only cancels editing (blur) and keeps the
  // half-written text intact; it must not reach overlay/menu/modal handlers.
  useEffect(() => {
    const onFieldEsc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const t = e.target as HTMLElement | null;
      if (!t || !isFieldEl(t)) return;
      e.preventDefault();
      e.stopPropagation();
      t.blur();
    };
    window.addEventListener("keydown", onFieldEsc, true);
    return () => window.removeEventListener("keydown", onFieldEsc, true);
  }, []);

  const runPreviewAction = useCallback(
    (action: "notes" | "tags" | "hash") => {
      if (!selected) return;
      const needMount = !previewOpen || !!rawHit || !!carvedHit;
      if (needMount) {
        setRawHit(null);
        setCarvedHit(null);
        setPreviewOpen(true);
        setPreviewDismissed(false);
        pendingPreviewAction.current = action;
        setPreviewActionSeq((v) => v + 1);
        return;
      }
      const api = previewApiRef.current;
      if (!api) {
        pendingPreviewAction.current = action;
        setPreviewActionSeq((v) => v + 1);
        return;
      }
      if (action === "notes") api.focusNotes();
      else if (action === "tags") api.focusTags();
      else api.computeHash();
    },
    [selected, previewOpen, rawHit, carvedHit]
  );

  // Execute a queued Ctrl+N / Ctrl+T / Ctrl+H action once the preview pane
  // has mounted its imperative API.
  useEffect(() => {
    if (!previewOpen || rawHit || carvedHit) return;
    const action = pendingPreviewAction.current;
    if (!action) return;
    const api = previewApiRef.current;
    if (!api) return;
    pendingPreviewAction.current = null;
    if (action === "notes") api.focusNotes();
    else if (action === "tags") api.focusTags();
    else api.computeHash();
  }, [previewActionSeq, previewOpen, rawHit, carvedHit, selected]);

  const clampSelectionToScope = useCallback((scope: HTMLElement | null) => {
    if (!scope || !scope.isConnected || clampingSelRef.current) return;
    if (isFieldEl(document.activeElement)) return;
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return;
    const range = sel.getRangeAt(0);
    if (range.collapsed) return;
    const sr = document.createRange();
    sr.selectNodeContents(scope);
    // Range entirely before or after the scope: drop the selection.
    if (
      range.compareBoundaryPoints(Range.START_TO_END, sr) <= 0 ||
      range.compareBoundaryPoints(Range.END_TO_START, sr) >= 0
    ) {
      clampingSelRef.current = true;
      sel.removeAllRanges();
      clampingSelRef.current = false;
      return;
    }
    const startBefore = range.compareBoundaryPoints(Range.START_TO_START, sr) < 0;
    const endAfter = range.compareBoundaryPoints(Range.END_TO_END, sr) > 0;
    if (!startBefore && !endAfter) return;
    const next = range.cloneRange();
    if (startBefore) next.setStart(sr.startContainer, sr.startOffset);
    if (endAfter) next.setEnd(sr.endContainer, sr.endOffset);
    clampingSelRef.current = true;
    sel.removeAllRanges();
    sel.addRange(next);
    clampingSelRef.current = false;
  }, []);

  const resolveScope = useCallback((): HTMLElement | null => {
    const sel = window.getSelection();
    if (sel && sel.rangeCount > 0 && !sel.isCollapsed) {
      const s = scopeOfNode(sel.anchorNode) ?? scopeOfNode(sel.focusNode);
      if (s) return s;
    }
    const focused = scopeOfNode(document.activeElement);
    if (focused) return focused;
    if (activeScopeRef.current?.isConnected) return activeScopeRef.current;
    return document.querySelector<HTMLElement>(".center [data-scope], .landing [data-scope]");
  }, []);

  useEffect(() => {
    const onPointerDown = (e: PointerEvent) => {
      if (isFieldEl(e.target)) {
        dragScopeRef.current = scopeOfNode(e.target as Node);
        return;
      }
      const scope = scopeOfNode(e.target as Node);
      dragScopeRef.current = scope;
      if (scope) activeScopeRef.current = scope;
    };
    const onPointerUp = () => {
      dragScopeRef.current = null;
    };
    const onFocusIn = (e: FocusEvent) => {
      const scope = scopeOfNode(e.target as Node);
      if (scope) activeScopeRef.current = scope;
    };
    const onSelectionChange = () => {
      if (clampingSelRef.current) return;
      const sel = window.getSelection();
      if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return;
      const scope = dragScopeRef.current ?? scopeOfNode(sel.anchorNode);
      if (scope) {
        activeScopeRef.current = scope;
        clampSelectionToScope(scope);
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("pointerup", onPointerUp, true);
    window.addEventListener("pointercancel", onPointerUp, true);
    window.addEventListener("focusin", onFocusIn, true);
    document.addEventListener("selectionchange", onSelectionChange);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("pointerup", onPointerUp, true);
      window.removeEventListener("pointercancel", onPointerUp, true);
      window.removeEventListener("focusin", onFocusIn, true);
      document.removeEventListener("selectionchange", onSelectionChange);
    };
  }, [clampSelectionToScope]);

  // Drop any leftover focus (e.g. a tab button clicked earlier) when the panel
  // changes from the keyboard. Otherwise the old tab keeps a focus ring and
  // Enter re-activates it instead of the active list.
  const blurActive = () => {
    const el = document.activeElement as HTMLElement | null;
    if (el && el !== document.body && typeof el.blur === "function") el.blur();
  };

  // Navigasi shortcut (registry `shortcuts.ts`): Ctrl+1..9 top-level tab,
  // Alt+1..x sub-tab, / search, ? Help, Ctrl+O add source, Ctrl+B sidebar,
  // Ctrl+A select all scoped, Ctrl+C copy scoped, Esc tutup overlay teratas.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      const inField =
        !!t &&
        (t.tagName === "INPUT" ||
          t.tagName === "TEXTAREA" ||
          t.tagName === "SELECT" ||
          t.isContentEditable);
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key;

      if (key === "Escape") {
        if (inField) return;
        // Dialogs and modals keep their own Esc handlers.
        if (document.querySelector(".modal-backdrop")) return;
        if (menu) {
          e.preventDefault();
          setMenu(null);
          return;
        }
        if (rawHit) {
          e.preventDefault();
          setRawHit(null);
          return;
        }
        if (carvedHit) {
          e.preventDefault();
          setCarvedHit(null);
          return;
        }
        if (previewOpen) {
          e.preventDefault();
          setPreviewOpen(false);
          setPreviewDismissed(true);
          return;
        }
        return;
      }
      if (inField) return;

      // Ctrl/Cmd+1..9: top-level tabs (Main, Overview, Timeline, Artifacts,
      // Annotations, Triage, Report, MCP, Help).
      if (mod && !e.altKey && /^[1-9]$/.test(key)) {
        e.preventDefault();
        const target = PANEL_ORDER[Number(key) - 1];
        if (target) {
          blurActive();
          setQuery("");
          setRawHit(null);
          setPanel(target);
        }
        return;
      }
      // Alt+1..x: sub-tab inside the active tab.
      if (e.altKey && !mod && /^[1-9]$/.test(key)) {
        const n = Number(key);
        if (panel === "timeline" && n <= 2) {
          e.preventDefault();
          blurActive();
          setTimelineKind(n === 1 ? "list" : "cluster");
        } else if (panel === "artifacts" && n <= 3) {
          e.preventDefault();
          blurActive();
          setArtKind(n === 1 ? "email" : n === 2 ? "web" : "deleted");
        } else if (panel === "annotations" && n <= 2) {
          e.preventDefault();
          blurActive();
          setAnnKind(n === 1 ? "tags" : "notes");
        } else if (panel === "help" && n <= 4) {
          e.preventDefault();
          blurActive();
          setHelpKind(n === 1 ? "about" : n === 2 ? "shortcuts" : n === 3 ? "tools" : "version");
        }
        return;
      }
      if (mod && !e.altKey && key.toLowerCase() === "b") {
        e.preventDefault();
        setSidebarHidden((v) => !v);
        return;
      }
      if (mod && !e.altKey && key.toLowerCase() === "a") {
        const scope = resolveScope();
        if (!scope) return;
        e.preventDefault();
        const sel = window.getSelection();
        if (!sel) return;
        sel.removeAllRanges();
        const range = document.createRange();
        range.selectNodeContents(scope);
        sel.addRange(range);
        activeScopeRef.current = scope;
        return;
      }
      if (mod && !e.altKey && key.toLowerCase() === "c") {
        if (isFieldEl(t)) return;
        const sel = window.getSelection();
        if (!sel || sel.isCollapsed) return;
        const scope = resolveScope();
        if (scope) clampSelectionToScope(scope);
        const text = window.getSelection()?.toString() ?? "";
        if (!text) return;
        e.preventDefault();
        void navigator.clipboard.writeText(text).catch(() => setErr("Clipboard is not available"));
        return;
      }
      if (mod && !e.altKey && key.toLowerCase() === "o") {
        e.preventDefault();
        setSidebarHidden(false);
        setBrowseAddOpen(true);
        return;
      }
      if (key === "/" && !mod && !e.altKey) {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }
      if (key === "?" && !mod && !e.altKey) {
        e.preventDefault();
        setQuery("");
        setRawHit(null);
        setPanel("help");
        setHelpKind("shortcuts");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [menu, rawHit, carvedHit, previewOpen, panel, resolveScope, clampSelectionToScope]);

  // Track center+preview area width to clamp the preview pane.
  useEffect(() => {
    const el = areaRef.current;
    if (!el) return;
    const update = () => setAreaW(el.clientWidth || window.innerWidth);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    window.addEventListener("resize", update);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [sidebarHidden]);

  const src: Source | null = st?.sources.find((s) => s.id === sourceId) ?? null;
  const volume = src?.volumes[0] ?? null;

  const pickSource = useCallback(
    (id: number) => {
      if (id === sourceId) return;
      setSourceId(id);
      setSelected(null);
      setContent(null);
      setPreviewOpen(false);
      setPreviewDismissed(false);
      setRawHit(null);
      setCarvedHit(null);
      setQuery("");
      setSearchRes(null);
      setPanel("main");
    },
    [sourceId]
  );

  // Load the whole tree for one volume, then start fully collapsed.
  useEffect(() => {
    if (!volume) {
      setTree(null);
      setTreeLoading(false);
      return;
    }
    let cancel = false;
    setTreeLoading(true);
    setTree(null);
    api<TreeResult>(`/api/tree?volume_id=${volume.id}`)
      .then((r) => {
        if (cancel) return;
        const b = buildTree(r.nodes);
        setTree(b);
        setCollapsed(new Set(b.dirIds));
        setTreeLoading(false);
      })
      .catch((e) => {
        if (cancel) return;
        setErr(String(e));
        setTreeLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [volume?.id, volume?.fs_type, volume?.stats.total]);

  // Search (debounced): File (names), Content (FTS5), All (merged, deduped).
  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setSearchRes(null);
      return;
    }
    const id = ++searchReq.current;
    const t = setTimeout(async () => {
      try {
        const params = new URLSearchParams({ q, limit: "200" });
        if (searchMode === "file") {
          params.set("all", "true");
          const r = await api<{ results: ApiNode[] }>(`/api/search?${params.toString()}`);
          if (id !== searchReq.current) return;
          setSearchRes(r.results.filter((n) => n.name !== "$OrphanFiles"));
        } else if (searchMode === "content") {
          const r = await api<{ results: ApiNode[] }>(`/api/search-content?${params.toString()}`);
          if (id !== searchReq.current) return;
          setSearchRes(r.results);
        } else {
          const nameP = api<{ results: ApiNode[] }>(`/api/search?${params.toString()}&all=true`);
          const contentP = api<{ results: ApiNode[] }>(`/api/search-content?${params.toString()}`);
          const [nr, cr] = await Promise.all([nameP, contentP]);
          if (id !== searchReq.current) return;
          const seen = new Map<string, ApiNode>();
          for (const n of nr.results) {
            if (n.name === "$OrphanFiles") continue;
            seen.set(`${n.volume_id}:${n.path}`, n);
          }
          for (const n of cr.results) {
            const k = `${n.volume_id}:${n.path}`;
            const prev = seen.get(k);
            seen.set(k, prev ? { ...prev, snippet: n.snippet } : n);
          }
          setSearchRes(Array.from(seen.values()));
        }
      } catch (e) {
        if (id === searchReq.current) setErr(String(e).replace(/^Error:\s*/, ""));
      }
    }, 220);
    return () => clearTimeout(t);
  }, [query, searchMode]);

  // Load tags when Annotations opens or the case changes.
  useEffect(() => {
    if (panel === "annotations") reloadTagsIfOpen(true);
  }, [panel, st, reloadTagsIfOpen]);

  // Timeline: List (optionally range-filtered) or Cluster chart (M10).
  useEffect(() => {
    if (panel !== "timeline") return;
    if (timelineKind === "list") {
      let cancel = false;
      const params = new URLSearchParams({ limit: "500" });
      if (timelineRange) {
        params.set("from", String(timelineRange.from));
        params.set("to", String(timelineRange.to));
        params.set("deleted", "true");
      }
      api<{ events: TimelineEvent[] }>(`/api/timeline?${params.toString()}`)
        .then((r) => {
          if (!cancel) setTimeline(r.events);
        })
        .catch((e) => {
          if (!cancel) setErr(String(e).replace(/^Error:\s*/, ""));
        });
      return () => {
        cancel = true;
      };
    }
    let cancel = false;
    setTimelineClusterLoading(true);
    setTimelineClusterErr(null);
    api<TimelineCluster>("/api/timeline/cluster")
      .then((r) => {
        if (!cancel) setTimelineCluster(r);
      })
      .catch((e) => {
        if (!cancel) setTimelineClusterErr(String(e).replace(/^Error:\s*/, ""));
      })
      .finally(() => {
        if (!cancel) setTimelineClusterLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [panel, st, timelineKind, timelineRange]);

  // Annotations > Notes: full cross-file list with optional text search.
  useEffect(() => {
    if (panel !== "annotations") return;
    let cancel = false;
    const t = setTimeout(async () => {
      setAnnNotesLoading(true);
      setAnnNotesErr(null);
      try {
        const params = new URLSearchParams();
        const q = annNotesQ.trim();
        if (q) params.set("q", q);
        const qs = params.toString();
        const r = await api<{ notes: Note[] }>(`/api/notes${qs ? `?${qs}` : ""}`);
        if (!cancel) setAnnNotes(r.notes);
      } catch (e) {
        if (!cancel) setAnnNotesErr(String(e).replace(/^Error:\s*/, ""));
      } finally {
        if (!cancel) setAnnNotesLoading(false);
      }
    }, annNotesQ.trim() ? 220 : 0);
    return () => {
      cancel = true;
      clearTimeout(t);
    };
  }, [panel, annNotesQ, notesSeq, st]);

  // Overview (M8): fetch when the Overview tab is open or data is invalidated.
  useEffect(() => {
    if (panel !== "overview") return;
    let cancel = false;
    setOverviewLoading(true);
    setOverviewErr(null);
    const url = ovSource == null ? "/api/overview" : `/api/overview?source_id=${ovSource}`;
    api<Overview>(url)
      .then((r) => {
        if (!cancel) setOverview(r);
      })
      .catch((e) => {
        if (!cancel) setOverviewErr(String(e).replace(/^Error:\s*/, ""));
      })
      .finally(() => {
        if (!cancel) setOverviewLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [panel, st, overviewSeq, ovSource]);

  // Drop a stale overview source filter if that source disappeared.
  useEffect(() => {
    if (ovSource != null && st && !st.sources.some((s) => s.id === ovSource)) {
      setOvSource(null);
    }
  }, [st, ovSource]);

  // Case-level note (stored in the case DB meta table).
  useEffect(() => {
    if (!st) return;
    let cancel = false;
    api<{ body: string }>("/api/case-note")
      .then((r) => {
        if (cancel) return;
        setCaseNote(r.body);
        setCaseNoteDraft(r.body);
      })
      .catch(() => {
        /* case note is optional */
      });
    return () => {
      cancel = true;
    };
  }, [st?.case_id]);

  useEffect(() => {
    try {
      localStorage.setItem("forlite.annKind", annKind);
    } catch {
      /* ignore */
    }
  }, [annKind]);

  const selectFile = useCallback(async (node: ApiNode, volumeId: number) => {
    if (node.kind === KIND_DIR) return;
    setSelected({ node, volumeId });
    setPreviewOpen(true);
    setPreviewDismissed(false);
    setRawHit(null);
    setCarvedHit(null);
    setContent(null);
    const reqId = ++contentReq.current;
    try {
      const c = await api<Content>(
        `/api/content?volume_id=${volumeId}&path=${encodeURIComponent(node.path)}`
      );
      if (reqId !== contentReq.current) return;
      setContent(c);
    } catch (e) {
      if (reqId === contentReq.current) setErr(String(e).replace(/^Error:\s*/, ""));
    }
  }, []);

  // Open an entry from any panel: preview only, panel/source stay intact.
  const openEntry = useCallback(
    (n: ApiNode) => {
      const vid = n.volume_id;
      if (vid === undefined || vid === null) {
        setErr("This item has no volume id");
        return;
      }
      if (n.kind === KIND_DIR) {
        void selectFile(n, vid);
        return;
      }
      void selectFile(n, vid);
    },
    [selectFile]
  );

  // See in Main: switch to Main, reveal node in tree, open preview.
  const bumpNotes = useCallback(() => {
    setNotesSeq((v) => v + 1);
    setOverviewSeq((v) => v + 1);
  }, []);

  const saveCaseNote = useCallback(async () => {
    setCaseNoteBusy(true);
    try {
      const r = await api<{ body: string }>("/api/case-note", {
        method: "PUT",
        body: JSON.stringify({ body: caseNoteDraft }),
      });
      setCaseNote(r.body);
      setOverviewSeq((v) => v + 1);
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setCaseNoteBusy(false);
    }
  }, [caseNoteDraft]);

  const deleteNote = useCallback(
    async (id: number) => {
      try {
        await api(`/api/notes/${id}`, { method: "DELETE" });
        bumpNotes();
      } catch (e) {
        setErr(String(e).replace(/^Error:\s*/, ""));
      }
    },
    [bumpNotes]
  );

  const seeInMain = useCallback(
    (n: ApiNode) => {
      const vid = n.volume_id;
      if (vid === undefined || vid === null || !st) return;
      let sid = n.source_id;
      if (sid === undefined || sid === null) {
        for (const s of st.sources) {
          if (s.volumes.some((v) => v.id === vid)) {
            sid = s.id;
            break;
          }
        }
      }
      setPanel("main");
      setQuery("");
      setRawHit(null);
      setCarvedHit(null);
      if (sid !== undefined && sid !== sourceId) setSourceId(sid);
      setRevealId(n.id || null);
      setRevealSeq((v) => v + 1);
      if (n.kind !== KIND_DIR) void selectFile(n, vid);
    },
    [st, sourceId, selectFile]
  );

  const openTreeFile = useCallback(
    (n: ApiNode) => {
      if (!volume) return;
      void selectFile(n, volume.id);
    },
    [volume, selectFile]
  );
  const onDownloadNode = useCallback(
    (n: ApiNode) => {
      const vid = n.volume_id ?? volume?.id;
      if (vid == null) return;
      let node = n;
      if (n.kind === KIND_DIR && n.path === "/" && !n.name) {
        node = { ...n, name: volume?.name || volume?.label || `volume-${vid}` };
      }
      setExportReq({ node, volumeId: vid });
      setDestOpen(true);
    },
    [volume]
  );
  const onTreeDownload = useCallback(
    (n: ApiNode, _isDir: boolean) => {
      onDownloadNode(n);
    },
    [onDownloadNode]
  );

  const onToggleTree = useCallback((id: number) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);
  const onExpandAllTree = useCallback(() => setCollapsed(new Set()), []);
  const onCollapseAllTree = useCallback(
    () => setCollapsed(new Set(tree?.dirIds ?? [])),
    [tree]
  );
  const onExpandIdsTree = useCallback((ids: number[]) => {
    setCollapsed((prev) => {
      if (!ids.some((id) => prev.has(id))) return prev;
      const next = new Set(prev);
      for (const id of ids) next.delete(id);
      return next;
    });
  }, []);
  const onCarvedOpen = useCallback((f: CarvedFile) => {
    setCarvedHit(f);
    setRawHit(null);
    setPreviewOpen(false);
  }, []);
  const onExportCarved = useCallback((f: CarvedFile) => {
    setCarvedExportReq(f);
    setCarvedDestOpen(true);
  }, []);
  const onErrorToast = useCallback((msg: string) => setErr(msg), []);

  // General shortcuts: download, preview note/hash/tag, raw scan, See in Main.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      const inField =
        !!t &&
        (t.tagName === "INPUT" ||
          t.tagName === "TEXTAREA" ||
          t.tagName === "SELECT" ||
          t.isContentEditable);
      if (inField) return;
      if (document.querySelector(".modal-backdrop")) return;
      const mod = e.ctrlKey || e.metaKey;
      if (!mod || e.altKey) return;
      const key = e.key.toLowerCase();
      if (key === "r" && e.shiftKey) {
        e.preventDefault();
        setQuery("");
        setRawHit(null);
        setPanel("grep");
        return;
      }
      if (e.shiftKey) return;
      if (key === "d") {
        if (!selected) return;
        e.preventDefault();
        onDownloadNode(selected.node);
        return;
      }
      if (key === "n") {
        if (!selected) return;
        e.preventDefault();
        runPreviewAction("notes");
        return;
      }
      if (key === "h") {
        if (!selected) return;
        e.preventDefault();
        runPreviewAction("hash");
        return;
      }
      if (key === "t") {
        if (!selected) return;
        e.preventDefault();
        runPreviewAction("tags");
        return;
      }
      if (key === "m") {
        if (panel === "main" || !selected) return;
        e.preventDefault();
        seeInMain(selected.node);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selected, panel, runPreviewAction, onDownloadNode, seeInMain]);
  const saveCaseNoteCb = useCallback(() => {
    void saveCaseNote();
  }, [saveCaseNote]);
  const deleteNoteCb = useCallback(
    (id: number) => {
      void deleteNote(id);
    },
    [deleteNote]
  );

  const copyToClipboard = useCallback(
    async (text: string) => {
      try {
        await navigator.clipboard.writeText(text);
      } catch {
        setErr("Clipboard is not available");
      }
    },
    []
  );
  const onTreeCopyPath = useCallback(
    (n: ApiNode) => {
      void copyToClipboard(n.path);
    },
    [copyToClipboard]
  );

  const openMenu: OpenMenu = useCallback((e, opts) => {
    const target = e.target as HTMLElement | null;
    if (target && target.closest("input, textarea, select")) return;
    e.preventDefault();
    e.stopPropagation();
    let scope = (e.currentTarget as HTMLElement | null)?.closest("[data-scope]") as HTMLElement | null;
    if (!scope) scope = activeScopeRef.current;
    if (scope) activeScopeRef.current = scope;
    const baseName = opts?.copyPath ? opts.copyPath.split("/").pop() || opts.copyPath : "";
    const copy = () => {
      // Read the selection at click time and clamp it to the scope.
      if (scope) clampSelectionToScope(scope);
      const sel = window.getSelection();
      let txt = sel && !sel.isCollapsed ? sel.toString() : "";
      // Plain copy is the file name, not the full path.
      if (!txt) txt = opts?.copyName ?? (opts?.copyText || baseName);
      if (txt) void copyToClipboard(txt);
    };
    const selectAll = () => {
      if (!scope) return;
      const sel = window.getSelection();
      if (!sel) return;
      sel.removeAllRanges();
      const range = document.createRange();
      range.selectNodeContents(scope);
      sel.addRange(range);
    };
    const items: MenuItem[] = [{ label: "Copy", onClick: copy }];
    if (opts?.copyPath) {
      const p = opts.copyPath;
      items.push({ label: "Copy path", onClick: () => void copyToClipboard(p) });
    }
    items.push({ label: "Select all", onClick: selectAll });
    if (opts?.extra && opts.extra.length > 0) {
      items.push({ separator: true });
      items.push(...opts.extra);
    }
    setMenu({
      x: Math.max(0, Math.min(e.clientX, window.innerWidth - u(200))),
      y: Math.max(0, Math.min(e.clientY, window.innerHeight - u(32) * items.length - u(16))),
      items,
    });
  }, [copyToClipboard, clampSelectionToScope]);

  const addTag = useCallback(
    async (nodeId: number, label: string) => {
      try {
        const t = await api<Tag>("/api/tags", {
          method: "POST",
          body: JSON.stringify({ node_id: nodeId, label }),
        });
        replaceTagsInContent((tags) => [...tags.filter((x) => x.label !== t.label), { ...t, node_id: nodeId }]);
        await reloadTagsIfOpen(panel === "annotations");
        setOverviewSeq((v) => v + 1);
      } catch (e) {
        setErr(String(e).replace(/^Error:\s*/, ""));
      }
    },
    [panel, reloadTagsIfOpen]
  );

  const removeTag = useCallback(
    async (tagId: number) => {
      try {
        await api<{ removed: number }>(`/api/tags/${tagId}`, { method: "DELETE" });
        replaceTagsInContent((tags) => tags.filter((t) => t.id !== tagId));
        await reloadTagsIfOpen(panel === "annotations");
        setOverviewSeq((v) => v + 1);
      } catch (e) {
        setErr(String(e).replace(/^Error:\s*/, ""));
      }
    },
    [panel, reloadTagsIfOpen]
  );

  const runGrep = useCallback(async () => {
    const pat = grepPattern.trim();
    if (!pat && !grepCtf) return;
    setGrepBusy(true);
    setGrepRes(null);
    setPanel("grep");
    setQuery("");
    try {
      const body: Record<string, unknown> = {
        pattern: pat,
        patterns: grepCtf ? ["flag{", "CTF{", "HTB{", "picoCTF{", "CTF_"] : [],
        max: 300,
      };
      if (grepAll) body.all = true;
      else if (volume) body.volume_id = volume.id;
      const r = await api<GrepResult>("/api/grep", { method: "POST", body: JSON.stringify(body) });
      setGrepRes(r);
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setGrepBusy(false);
    }
  }, [grepPattern, grepCtf, grepAll, volume]);

  const addSource = useCallback(async () => {
    const p = addPath.trim();
    if (!p) return;
    setAdding(true);
    setAddProgress({ stage: "opening image", done: 0, total: 100 });
    try {
      const body: Record<string, unknown> = { path: p };
      if (addPass) body.passphrase = addPass;
      const r = await api<{ source_id: number }>("/api/sources", {
        method: "POST",
        body: JSON.stringify(body),
      });
      setAddPath("");
      setAddPass("");
      await refresh(r.source_id);
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setAdding(false);
      setAddProgress(null);
    }
  }, [addPath, addPass, refresh]);

  const deleteSource = useCallback(async () => {
    const target = deleteReq;
    if (!target) return;
    setDeletingSource(true);
    try {
      await api(`/api/sources/${target.id}`, { method: "DELETE" });
      if (sourceId === target.id) {
        setSelected(null);
        setContent(null);
        setPreviewOpen(false);
        setPreviewDismissed(false);
        setRawHit(null);
        setQuery("");
        setSearchRes(null);
      }
      if (ovSource === target.id) setOvSource(null);
      setDeleteReq(null);
      setOverviewSeq((v) => v + 1);
      await refresh();
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setDeletingSource(false);
    }
  }, [deleteReq, sourceId, ovSource, refresh]);

  const unlockVolume = useCallback(
    async (volumeId: number) => {
      if (!unlockPass) {
        setErr("LUKS passphrase is empty");
        return;
      }
      setUnlocking(true);
      try {
        await api("/api/unlock", {
          method: "POST",
          body: JSON.stringify({ volume_id: volumeId, passphrase: unlockPass }),
        });
        setUnlockPass("");
        await refresh();
      } catch (e) {
        setErr(String(e).replace(/^Error:\s*/, ""));
      } finally {
        setUnlocking(false);
      }
    },
    [unlockPass, refresh]
  );

  const runTriage = useCallback(async () => {
    setTriageBusy(true);
    try {
      const body: Record<string, unknown> = { quick: triageQuick };
      if (!triageAll && sourceId) body.source_id = sourceId;
      const r = await api<TriageReport>("/api/triage", { method: "POST", body: JSON.stringify(body) });
      setTriageRes(r);
      setOverviewSeq((v) => v + 1);
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setTriageBusy(false);
    }
  }, [triageQuick, triageAll, sourceId]);
  const runTriageCb = useCallback(() => {
    void runTriage();
  }, [runTriage]);

  const closeCase = useCallback(async () => {
    try {
      await api(`/api/cases/${encodeURIComponent(st?.case_id ?? "current")}/close`, { method: "POST" });
    } catch (e) {
      setErr(String(e).replace(/^Error:\s*/, ""));
      return;
    }
    onClosed();
  }, [st?.case_id, onClosed]);

  const doExport = useCallback(
    async (node: ApiNode, volumeId: number, dest: string, overwrite: boolean) => {
      setExportMsg(`Exporting ${node.name}…`);
      try {
        const r = await api<{ files: number; bytes: number; target: string }>("/api/export", {
          method: "POST",
          body: JSON.stringify({ volume_id: volumeId, path: node.path, dest_dir: dest, overwrite }),
        });
        setExportMsg(`Exported ${r.files} files (${fmtSize(r.bytes)}) to ${r.target}`);
      } catch (e) {
        const msg = String(e).replace(/^Error:\s*/, "");
        if (!overwrite && msg.includes("already exists")) {
          if (window.confirm(`${msg}\n\nOverwrite the existing target?`)) {
            await doExport(node, volumeId, dest, true);
            return;
          }
          setExportMsg(null);
          return;
        }
        setExportMsg(null);
        setErr(msg);
      }
    },
    []
  );

  const doExportCarved = useCallback(
    async (file: CarvedFile, dest: string, overwrite: boolean) => {
      setExportMsg(`Exporting carved ${file.kind}…`);
      try {
        const r = await api<{ path: string; bytes: number }>("/api/artifacts/carved/export", {
          method: "POST",
          body: JSON.stringify({
            volume_id: file.volume_id,
            offset: file.offset,
            size: file.size,
            kind: file.ext,
            dest_dir: dest,
            overwrite,
          }),
        });
        setExportMsg(`Exported carved ${file.kind} (${fmtSize(r.bytes)}) → ${r.path}`);
      } catch (e) {
        const msg = String(e).replace(/^Error:\s*/, "");
        if (!overwrite && msg.includes("already exists")) {
          if (window.confirm(`${msg}\n\nOverwrite the existing target?`)) {
            await doExportCarved(file, dest, true);
            return;
          }
          setExportMsg(null);
          return;
        }
        setExportMsg(null);
        setErr(msg);
      }
    },
    []
  );

  const drillTimeline = useCallback((from: number, to: number) => {
    setTimelineRange({ from, to });
    setTimelineKind("list");
    setTimeline(null);
  }, []);

  const drillTimelineFromOverview = useCallback((from: number, to: number) => {
    setTimelineRange({ from, to });
    setTimelineKind("list");
    setTimeline(null);
    setQuery("");
    setRawHit(null);
    setCarvedHit(null);
    setPanel("timeline");
  }, []);

  const setTimelineRangeFilter = useCallback((from: number, to: number) => {
    setTimelineRange({ from, to });
    setTimeline(null);
  }, []);

  const clearTimelineRange = useCallback(() => {
    setTimelineRange(null);
    setTimeline(null);
  }, []);

  const dataVersion = (st?.sources ?? [])
    .map(
      (s) =>
        `${s.id}:${s.state}:${s.volumes
          .map((v) => `${v.id}:${v.stats.total}:${v.stats.deleted}:${v.fs_type}`)
          .join(",")}`
    )
    .join("|");

  const centerMode: Panel | "search" = query.trim() && panel !== "grep" ? "search" : panel;

  const overlay = areaW < TREE_MIN + PREVIEW_MIN + DIVIDER_W;
  const maxPreview = Math.max(PREVIEW_MIN, areaW - TREE_MIN - DIVIDER_W);
  const effPreviewW = Math.min(Math.max(previewWidth, PREVIEW_MIN), maxPreview);
  const showRight = !!rawHit || !!carvedHit || (previewOpen && !!selected);

  const startDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    if (overlay) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = effPreviewW;
    const move = (ev: PointerEvent) => {
      const next = startW - (ev.clientX - startX);
      setPreviewWidth(Math.min(Math.max(next, PREVIEW_MIN), maxPreview));
    };
    const up = () => {
      document.body.classList.remove("resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
    };
    document.body.classList.add("resizing");
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const navItems: { key: Panel; label: string; title: string }[] = [
    { key: "main", label: "Main", title: "Volume tree" },
    { key: "overview", label: "Overview", title: "Case overview" },
    { key: "timeline", label: "Timeline", title: "Timeline of all files (mtime)" },
    { key: "artifacts", label: "Artifacts", title: "Email and web artifacts (Chrome/Firefox) extracted from the case" },
    { key: "annotations", label: "Annotations", title: "Analyst tags and notes added to evidence" },
    { key: "triage", label: "Triage", title: "CTF triage: flags, suspicious names, deleted files" },
    { key: "report", label: "Report", title: "Interactive case report" },
    { key: "mcp", label: "MCP", title: "Connect AI agents over MCP (setup, harness install, manual config)" },
    { key: "help", label: "Help", title: "About Forlite, keyboard shortcuts, tools, and version" },
  ];

  const placeholder =
    searchMode === "content"
      ? "Search file contents (FTS5)…"
      : searchMode === "all"
        ? "Search file names and contents…"
        : "Search file names…";

  const showUnlock = volume?.luks && (volume.luks_locked || !volume.key_in_memory);

  return (
    <div className="app">
      <header className="topbar two-rows">
        <div className="topbar-row2">
          <nav className="text-nav" aria-label="Views">
            {navItems.map((it) => (
              <button
                key={it.key}
                className={"nav-link" + (!query.trim() && panel === it.key ? " active" : "")}
                aria-pressed={!query.trim() && panel === it.key}
                title={it.title}
                onClick={(e) => {
                  e.currentTarget.blur();
                  setQuery("");
                  setRawHit(null);
                  setPanel(it.key);
                }}
              >
                {it.label}
              </button>
            ))}
          </nav>
          <div className="search-bar">
            <input
              ref={searchInputRef}
              className="input search"
              placeholder={placeholder}
              aria-label="Search evidence"
              value={query}
              onChange={(e) => {
                const v = e.target.value;
                setQuery(v);
                if (v && panel === "grep") setPanel("main");
                setRawHit(null);
              }}
            />
            <div className="radio-group" role="radiogroup" aria-label="Search mode">
              {(
                [
                  { id: "file", label: "File", title: "Search file names and paths" },
                  { id: "content", label: "Content", title: "Search text file contents (FTS5)" },
                  { id: "all", label: "All", title: "Search names and contents (case-wide)" },
                ] as { id: SearchMode; label: string; title: string }[]
              ).map((m) => (
                <label key={m.id} className="radio-chk" title={m.title}>
                  <input
                    type="radio"
                    name="search-mode"
                    checked={searchMode === m.id}
                    onChange={() => setSearchMode(m.id)}
                  />
                  {m.label}
                </label>
              ))}
            </div>
            <button
              className="btn small rawscan-btn"
              onClick={() => {
                setQuery("");
                setRawHit(null);
                setPanel("grep");
              }}
              title="Raw scan: search raw volume bytes with Aho-Corasick (slack, deleted, binary)"
            >
              Raw scan
            </button>
          </div>
        </div>
      </header>

      <div className="body">
        {!sidebarHidden && (
          <aside className="sidebar" id="sources-sidebar">
            <button
              className="sidebar-handle"
              aria-label="Hide sources"
              title="Hide sources (Ctrl/Cmd+B)"
              aria-expanded={true}
              aria-controls="sources-sidebar"
              onClick={() => setSidebarHidden(true)}
            >
              &gt;
            </button>
            <div className="case-head" title={st?.case_path ?? ""}>
              <div className="case-head-label">CASE</div>
              <div className="case-head-title">{st?.case_title ?? st?.case ?? ""}</div>
            </div>
            <div className="add-box">
              <div className="side-title">ADD DATA SOURCE</div>
              <div className="path-pick-row">
                <input
                  className="input"
                  placeholder="/path/to/image.img"
                  aria-label="Evidence path"
                  value={addPath}
                  onChange={(e) => setAddPath(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void addSource();
                  }}
                  disabled={adding}
                />
                <button
                  className="btn browse-btn"
                  onClick={() => setBrowseAddOpen(true)}
                  title="Open the filesystem browse dialog"
                  disabled={adding}
                >
                  Browse…
                </button>
              </div>
              <input
                className="input"
                type="password"
                placeholder="LUKS passphrase (optional)"
                aria-label="LUKS passphrase"
                value={addPass}
                onChange={(e) => setAddPass(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addSource();
                }}
                disabled={adding}
              />
              <button className="btn btn-primary wide" onClick={() => void addSource()} disabled={adding}>
                {adding ? "Indexing…" : "Add & index"}
              </button>
              {adding && (
                <ProgressBar
                  compact
                  stage={addProgress?.stage ?? "preparing evidence"}
                  done={addProgress?.done ?? 0}
                  total={addProgress?.total ?? 100}
                />
              )}
            </div>

            <div className="side-title sources-title">
              <span>SOURCES</span>
              <span className="sources-count">{st?.sources.length ?? 0}</span>
            </div>
            <div className="source-list" data-scope="sources" onContextMenu={(e) => openMenu(e)}>
              {(st?.sources ?? []).map((s) => {
                const v = s.volumes[0];
                return (
                  <div key={s.id} className="source-row">
                    <button
                      className={"source" + (s.id === sourceId ? " active" : "")}
                      onClick={() => pickSource(s.id)}
                      title={s.path}
                    >
                      <div className="source-name">
                        <span className="badge">{s.format}</span>
                        {s.path.split("/").pop() || s.path}
                      </div>
                      <div className="source-meta">
                        {s.state === "ready" && v
                          ? `${v.fs_type}${v.label ? " · " + v.label : ""} · ${v.stats.total.toLocaleString()} entries`
                          : s.state}
                        {v?.luks_locked ? " · locked" : ""}
                        {v && v.stats.deleted > 0 ? ` · ${v.stats.deleted} deleted` : ""}
                      </div>
                    </button>
                    <button
                      className="source-del"
                      aria-label={`Remove ${s.path} from case`}
                      title="Remove from case (original evidence file is not deleted)"
                      disabled={adding || deletingSource || s.state === "queued" || s.state === "indexing"}
                      onClick={() => setDeleteReq(s)}
                    >
                      ×
                    </button>
                  </div>
                );
              })}
              {(st?.sources ?? []).length === 0 && (
                <div className="muted small pad-side">No sources yet.</div>
              )}
            </div>

            <div className="side-foot">
              <div className="muted small">Forlite · local 127.0.0.1</div>
              {updateNotice && (
                <button
                  className="btn small side-update-btn"
                  onClick={() => {
                    setQuery("");
                    setRawHit(null);
                    setPanel("help");
                    setHelpKind("version");
                  }}
                  title="Open Help › Version"
                >
                  Update available: v{updateNotice.version}
                </button>
              )}
              <button className="btn small close-case-btn" onClick={() => void closeCase()} title="Close this case and return to the case landing page">
                Close case
              </button>
            </div>
          </aside>
        )}
        {sidebarHidden && (
          <button
            className="sidebar-handle collapsed"
            aria-label="Show sources"
            title="Show sources (Ctrl/Cmd+B)"
            aria-expanded={false}
            aria-controls="sources-sidebar"
            onClick={() => setSidebarHidden(false)}
          >
            &lt;
          </button>
        )}

        <div className="area" ref={areaRef}>
          <main className="center">
            {centerMode === "grep" && (
              <div className="grepbar">
                <input
                  className="input"
                  placeholder="literal pattern, e.g. password"
                  aria-label="Grep pattern"
                  value={grepPattern}
                  onChange={(e) => setGrepPattern(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void runGrep();
                  }}
                  autoFocus
                />
                <label className="chk" title="Include built-in CTF flag patterns">
                  <input type="checkbox" checked={grepCtf} onChange={(e) => setGrepCtf(e.target.checked)} />
                  CTF patterns
                </label>
                <label className="chk" title="Scan all sources">
                  <input type="checkbox" checked={grepAll} onChange={(e) => setGrepAll(e.target.checked)} />
                  all sources
                </label>
                <button className="btn btn-primary" onClick={() => void runGrep()} disabled={grepBusy}>
                  {grepBusy ? "Scanning…" : "Scan image"}
                </button>
                <GrepSummary res={grepRes} />
              </div>
            )}

            {showUnlock && volume && (
              <div className="unlock-box">
                <div>
                  <b>
                    LUKS{volume.luks!.version} · {volume.luks!.cipher}-{volume.luks!.mode}
                  </b>
                  {volume.luks_locked
                    ? " — locked volume. Enter the passphrase to unlock and index its contents."
                    : " — volume already unlocked in the database, but its key is not in server memory. Enter the passphrase to read it."}
                </div>
                <div className="unlock-row">
                  <input
                    className="input"
                    type="password"
                    placeholder="LUKS passphrase"
                    aria-label="LUKS passphrase"
                    value={unlockPass}
                    onChange={(e) => setUnlockPass(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void unlockVolume(volume.id);
                    }}
                  />
                  <button
                    className="btn btn-primary"
                    onClick={() => void unlockVolume(volume.id)}
                    disabled={unlocking || !unlockPass}
                  >
                    {unlocking ? "Unlocking…" : volume.luks_locked ? "Unlock & index" : "Load key"}
                  </button>
                </div>
              </div>
            )}

            {centerMode === "grep" ? (
              <GrepView
                res={grepRes}
                busy={grepBusy}
                openMenu={openMenu}
                onHit={(s, h) =>
                  setRawHit({
                    source_id: s.source_id ?? 0,
                    offset: h.offset,
                    pattern_text: h.pattern_text,
                    context: h.context,
                    work_path: s.work_path,
                  })
                }
              />
            ) : centerMode === "overview" ? (
              <OverviewView
                data={overview}
                loading={overviewLoading}
                error={overviewErr}
                sources={st?.sources ?? []}
                sourceFilter={ovSource}
                onSourceFilter={setOvSource}
                onOpen={openEntry}
                onDrill={drillTimelineFromOverview}
                onGoto={(p, sub) => {
                  if (p === "annotations" && sub) setAnnKind(sub);
                  setQuery("");
                  setRawHit(null);
                  setPanel(p);
                }}
                openMenu={openMenu}
              />
            ) : centerMode === "timeline" ? (
              <TimelineView
                events={timeline}
                mode={timelineKind}
                onModeChange={setTimelineKind}
                cluster={timelineCluster}
                clusterLoading={timelineClusterLoading}
                clusterErr={timelineClusterErr}
                range={timelineRange}
                onDrill={drillTimeline}
                onRangeChange={setTimelineRangeFilter}
                onClearRange={clearTimelineRange}
                onOpen={openEntry}
                seeInMain={seeInMain}
                openMenu={openMenu}
                onDownload={onDownloadNode}
                kbdActive={!query.trim()}
                autoOpen={!previewDismissed}
                selected={selected}
              />
            ) : centerMode === "artifacts" ? (
              <ArtifactsView
                kind={artKind}
                onKindChange={setArtKind}
                sources={st?.sources ?? []}
                dataVersion={dataVersion}
                onOpen={openEntry}
                seeInMain={seeInMain}
                openMenu={openMenu}
                onError={onErrorToast}
                onDownload={onDownloadNode}
                onCarvedOpen={onCarvedOpen}
                onExportCarved={onExportCarved}
                selected={selected}
                kbdActive={!query.trim()}
                autoOpen={!previewDismissed}
              />
            ) : centerMode === "annotations" ? (
              <AnnotationsView
                tab={annKind}
                onTabChange={setAnnKind}
                tags={tagsList}
                notes={annNotes}
                notesLoading={annNotesLoading}
                notesError={annNotesErr}
                notesQuery={annNotesQ}
                setNotesQuery={setAnnNotesQ}
                onOpen={openEntry}
                seeInMain={seeInMain}
                openMenu={openMenu}
                caseNote={caseNote}
                caseNoteDraft={caseNoteDraft}
                caseNoteBusy={caseNoteBusy}
                onCaseNoteDraft={setCaseNoteDraft}
                onSaveCaseNote={saveCaseNoteCb}
                onDeleteNote={deleteNoteCb}
                onDownload={onDownloadNode}
                onRemoveTag={removeTag}
                selected={selected}
                kbdActive={!query.trim()}
                autoOpen={!previewDismissed}
              />
            ) : centerMode === "triage" ? (
              <TriageView
                res={triageRes}
                busy={triageBusy}
                quick={triageQuick}
                setQuick={setTriageQuick}
                all={triageAll}
                setAll={setTriageAll}
                onRun={runTriageCb}
                onOpen={openEntry}
                seeInMain={seeInMain}
                openMenu={openMenu}
                onDownload={onDownloadNode}
                kbdActive={!query.trim()}
                autoOpen={!previewDismissed}
                selected={selected}
              />
            ) : centerMode === "report" ? (
              <ReportView
                sourceId={sourceId}
                onOpen={openEntry}
                openMenu={openMenu}
              />
            ) : centerMode === "mcp" ? (
              <McpView openMenu={openMenu} />
            ) : centerMode === "help" ? (
              <HelpView
                tab={helpKind}
                onTabChange={setHelpKind}
                version={st?.version ?? ""}
                openMenu={openMenu}
                onOpenMcp={() => {
                  setQuery("");
                  setRawHit(null);
                  setPanel("mcp");
                }}
              />
            ) : centerMode === "search" ? (
              <SearchView
                results={searchRes}
                mode={searchMode}
                onOpen={openEntry}
                seeInMain={seeInMain}
                openMenu={openMenu}
                selected={selected}
                onDownload={onDownloadNode}
              />
            ) : !volume ? (
              <div className="empty">
                <h2>No evidence yet</h2>
                <p>
                  Pick an image file with the Browse button on the left, or add another data source to this case.
                  It is indexed immediately — no host step.
                </p>
                <button className="btn btn-primary" onClick={() => setBrowseAddOpen(true)}>
                  Browse file…
                </button>
              </div>
            ) : (
              <TreeView
                key={volume.id}
                roots={tree?.roots ?? null}
                total={tree?.total ?? 0}
                loading={treeLoading}
                collapsed={collapsed}
                onToggle={onToggleTree}
                onExpandAll={onExpandAllTree}
                onCollapseAll={onCollapseAllTree}
                onExpandIds={onExpandIdsTree}
                selectedId={selected?.node.id}
                onOpenFile={openTreeFile}
                revealId={revealId}
                revealSeq={revealSeq}
                kbdActive={!query.trim()}
                autoOpen={!previewDismissed}
                openMenu={openMenu}
                onDownload={onTreeDownload}
                onCopyPath={onTreeCopyPath}
              />
            )}
          </main>

          {showRight && !overlay && (
            <div
              className="splitter"
              role="separator"
              aria-orientation="vertical"
              aria-label="Resize preview pane"
              aria-valuenow={Math.round(effPreviewW)}
              aria-valuemin={PREVIEW_MIN}
              aria-valuemax={Math.round(maxPreview)}
              tabIndex={0}
              title="Drag to resize preview · double-click to reset · arrow keys to adjust"
              onPointerDown={startDrag}
              onDoubleClick={() => setPreviewWidth(defaultPreviewWidth())}
              onKeyDown={(e) => {
                if (e.key === "ArrowLeft") {
                  e.preventDefault();
                  setPreviewWidth(Math.min(Math.max(effPreviewW + (e.shiftKey ? u(64) : u(16)), PREVIEW_MIN), maxPreview));
                } else if (e.key === "ArrowRight") {
                  e.preventDefault();
                  setPreviewWidth(Math.min(Math.max(effPreviewW - (e.shiftKey ? u(64) : u(16)), PREVIEW_MIN), maxPreview));
                }
              }}
            />
          )}

          {showRight && (
            <aside
              className={"preview" + (overlay ? " overlay" : "")}
              style={{ width: overlay ? PREVIEW_MIN : effPreviewW }}
              aria-label="File preview"
            >
              {carvedHit ? (
                <CarvedPreview
                  key={`${carvedHit.volume_id}:${carvedHit.offset}:${carvedHit.kind}`}
                  file={carvedHit}
                  onClose={() => setCarvedHit(null)}
                  openMenu={openMenu}
                  onExport={() => {
                    setCarvedExportReq(carvedHit);
                    setCarvedDestOpen(true);
                  }}
                />
              ) : rawHit ? (
                <RawHitPreview
                  key={`${rawHit.source_id}:${rawHit.offset}`}
                  hit={rawHit}
                  onClose={() => setRawHit(null)}
                  openMenu={openMenu}
                />
              ) : (
                selected && (
                  <Preview
                    key={`${selected.volumeId}:${selected.node.path}`}
                    sel={selected}
                    content={content}
                    onAddTag={addTag}
                    onRemoveTag={removeTag}
                    onClose={() => {
                      setPreviewOpen(false);
                      setPreviewDismissed(true);
                    }}
                    openMenu={openMenu}
                    onError={onErrorToast}
                    onNotesChanged={bumpNotes}
                    apiRef={previewApiRef}
                  />
                )
              )}
            </aside>
          )}
        </div>
      </div>

      {browseAddOpen && (
        <BrowseDialog
          initialPath={addPath.trim()}
          onClose={() => setBrowseAddOpen(false)}
          onPick={(p) => {
            setAddPath(p);
            setBrowseAddOpen(false);
          }}
        />
      )}

      {destOpen && exportReq && (
        <BrowseDialog
          mode="folder"
          title={`Save "${exportReq.node.name}" to folder`}
          initialPath={exportLastDir || addPath.trim()}
          onClose={() => {
            setDestOpen(false);
            setExportReq(null);
          }}
          onPick={(dest) => {
            const req = exportReq;
            setDestOpen(false);
            setExportReq(null);
            setExportLastDir(dest);
            void doExport(req.node, req.volumeId, dest, false);
          }}
        />
      )}

      {carvedDestOpen && carvedExportReq && (
        <BrowseDialog
          mode="folder"
          title={`Export carved ${carvedExportReq.kind} to folder`}
          initialPath={exportLastDir || addPath.trim()}
          onClose={() => {
            setCarvedDestOpen(false);
            setCarvedExportReq(null);
          }}
          onPick={(dest) => {
            const req = carvedExportReq;
            setCarvedDestOpen(false);
            setCarvedExportReq(null);
            setExportLastDir(dest);
            void doExportCarved(req, dest, false);
          }}
        />
      )}

      {deleteReq && (
        <div
          className="modal-backdrop"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget && !deletingSource) setDeleteReq(null);
          }}
        >
          <div
            className="modal confirm-modal"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="confirm-remove-title"
            aria-describedby="confirm-remove-desc"
          >
            <div className="modal-head">
              <h3 id="confirm-remove-title">Remove evidence source?</h3>
            </div>
            <div className="confirm-body" id="confirm-remove-desc">
              <p>
                Remove <b className="mono" title={deleteReq.path}>{deleteReq.path.split("/").pop() || deleteReq.path}</b>{" "}
                from this case?
              </p>
              <p className="muted small">
                This removes the source and its indexed data (volumes, files, tags, notes and cached
                artifacts) from the case database. The original evidence file on disk is not touched.
              </p>
            </div>
            <div className="confirm-actions">
              <button className="btn" onClick={() => setDeleteReq(null)} disabled={deletingSource}>
                Cancel
              </button>
              <button className="btn btn-danger" onClick={() => void deleteSource()} disabled={deletingSource}>
                {deletingSource ? "Removing…" : "Remove from case"}
              </button>
            </div>
          </div>
        </div>
      )}

      {menu && (
        <div
          className="ctx-menu"
          role="menu"
          style={{ left: menu.x, top: menu.y }}
          onMouseDown={(e) => e.stopPropagation()}
          onContextMenu={(e) => e.preventDefault()}
        >
          {menu.items.map((it, i) =>
            it.separator ? (
              <div key={`sep-${i}`} className="ctx-sep" />
            ) : (
              <button
                key={`${it.label}-${i}`}
                role="menuitem"
                className="ctx-item"
                disabled={it.disabled}
                title={it.title}
                onClick={() => {
                  setMenu(null);
                  it.onClick?.();
                }}
              >
                {it.label}
              </button>
            )
          )}
        </div>
      )}

      {err && (
        <div className="toast" role="alert" onClick={() => setErr(null)} title="Click to dismiss">
          {err}
        </div>
      )}
      {exportMsg && (
        <div
          className="toast info"
          role="status"
          onClick={() => setExportMsg(null)}
          title="Click to dismiss"
        >
          {exportMsg}
        </div>
      )}
    </div>
  );
}

const TreeView = memo(function TreeView({
  roots,
  total,
  loading,
  collapsed,
  onToggle,
  onExpandAll,
  onCollapseAll,
  onExpandIds,
  selectedId,
  onOpenFile,
  revealId,
  revealSeq,
  kbdActive,
  autoOpen,
  openMenu,
  onDownload,
  onCopyPath,
}: {
  roots: TreeNode[] | null;
  total: number;
  loading: boolean;
  collapsed: Set<number>;
  onToggle: (id: number) => void;
  onExpandAll: () => void;
  onCollapseAll: () => void;
  onExpandIds: (ids: number[]) => void;
  selectedId?: number;
  onOpenFile: (n: ApiNode) => void;
  revealId: number | null;
  revealSeq: number;
  kbdActive: boolean;
  autoOpen: boolean;
  openMenu: OpenMenu;
  onDownload: (n: ApiNode, isDir: boolean) => void;
  onCopyPath: (n: ApiNode) => void;
}) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(640);
  const rows = useMemo(() => (roots ? flattenTree(roots, collapsed) : []), [roots, collapsed]);
  const rowsRef = useRef<FlatRow[]>(rows);
  rowsRef.current = rows;
  const rowIndex = useMemo(() => {
    const m = new Map<number, number>();
    rows.forEach((r, i) => m.set(r.t.node.id, i));
    return m;
  }, [rows]);
  const rowIndexRef = useRef(rowIndex);
  rowIndexRef.current = rowIndex;
  const scrollRaf = useRef(0);

  const handleScroll = (e: React.UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    if (scrollRaf.current) return;
    scrollRaf.current = requestAnimationFrame(() => {
      scrollRaf.current = 0;
      setScrollTop(el.scrollTop);
    });
  };
  useEffect(() => {
    return () => {
      if (scrollRaf.current) cancelAnimationFrame(scrollRaf.current);
    };
  }, []);
  const lastReveal = useRef(0);
  const [cursorId, setCursorId] = useState<number | null>(null);
  const cursorRef = useRef<number | null>(null);

  // Keep the tree cursor aligned with a file opened from another panel.
  useEffect(() => {
    if (selectedId != null) {
      cursorRef.current = selectedId;
      setCursorId(selectedId);
    } else {
      cursorRef.current = null;
      setCursorId(null);
    }
  }, [selectedId]);

  // Arrows/Page keys move through visible rows; a file opens in the preview
  // pane, a folder is only selected (Enter expands/collapses it).
  useEffect(() => {
    if (!kbdActive) return;
    const onKey = (e: KeyboardEvent) => {
      const key = e.key;
      if (
        key !== "ArrowDown" &&
        key !== "ArrowUp" &&
        key !== "PageDown" &&
        key !== "PageUp" &&
        key !== "Home" &&
        key !== "End" &&
        key !== "Enter"
      )
        return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (
        t &&
        (t.tagName === "INPUT" ||
          t.tagName === "TEXTAREA" ||
          t.tagName === "SELECT" ||
          t.isContentEditable)
      ) {
        return;
      }
      if (document.querySelector(".modal-backdrop")) return;
      const list = rowsRef.current;
      if (list.length === 0) return;
      const cur = cursorRef.current;
      let idx = cur == null ? -1 : (rowIndexRef.current.get(cur) ?? -1);
      if (key === "Enter") {
        if (idx < 0) return;
        e.preventDefault();
        const r = list[idx];
        const n = r.t.node;
        if (n.kind === KIND_DIR) {
          if (r.hasChildren) onToggle(n.id);
        } else {
          onOpenFile(n);
        }
        return;
      }
      e.preventDefault();
      const el = scrollerRef.current;
      const page = el
        ? Math.max(1, Math.floor((el.clientHeight - TREE_HEAD_H) / TREE_ROW_H))
        : 10;
      if (idx < 0) {
        idx = key === "ArrowUp" || key === "PageUp" || key === "End" ? list.length - 1 : 0;
      } else if (key === "ArrowDown") idx = Math.min(list.length - 1, idx + 1);
      else if (key === "ArrowUp") idx = Math.max(0, idx - 1);
      else if (key === "PageDown") idx = Math.min(list.length - 1, idx + page);
      else if (key === "PageUp") idx = Math.max(0, idx - page);
      else if (key === "Home") idx = 0;
      else if (key === "End") idx = list.length - 1;
      const r = list[idx];
      const n = r.t.node;
      cursorRef.current = n.id;
      setCursorId(n.id);
      if (el) {
        const top = TREE_HEAD_H + idx * TREE_ROW_H;
        const bottom = top + TREE_ROW_H;
        if (top < el.scrollTop + TREE_HEAD_H) el.scrollTop = idx * TREE_ROW_H;
        else if (bottom > el.scrollTop + el.clientHeight) el.scrollTop = bottom - el.clientHeight;
      }
      // Arrows only move the cursor after the preview was closed; Enter opens.
      if (n.kind !== KIND_DIR && autoOpen) onOpenFile(n);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [kbdActive, autoOpen, onToggle, onOpenFile]);

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    const update = () => setViewport(el.clientHeight || 640);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [roots === null]);

  // On reveal from "See in Main": expand only the target's ancestors, then
  // scroll the target row to the center without disturbing other folders.
  useEffect(() => {
    if (!revealId || !roots || revealSeq === lastReveal.current) return;
    lastReveal.current = revealSeq;
    const parent = new Map<number, number | null>();
    const stack: { t: TreeNode; p: number | null }[] = [];
    for (const r of roots) stack.push({ t: r, p: null });
    let found = false;
    while (stack.length) {
      const { t, p } = stack.pop()!;
      parent.set(t.node.id, p);
      if (t.node.id === revealId) found = true;
      for (const c of t.children) stack.push({ t: c, p: t.node.id });
    }
    if (!found) return;
    const anc: number[] = [];
    let cur = parent.get(revealId) ?? null;
    while (cur !== null) {
      anc.push(cur);
      cur = parent.get(cur) ?? null;
    }
    if (anc.length) onExpandIds(anc);
    const scrollNow = () => {
      const idx = rowsRef.current.findIndex((r) => r.t.node.id === revealId);
      const el = scrollerRef.current;
      if (idx < 0 || !el) return;
      el.scrollTop = Math.max(0, idx * TREE_ROW_H - el.clientHeight / 2 + TREE_ROW_H);
    };
    requestAnimationFrame(() => requestAnimationFrame(scrollNow));
  }, [revealId, revealSeq, roots, onExpandIds]);

  if (loading) return <div className="muted pad">Loading directory tree…</div>;
  if (!roots) return <div className="muted pad">No readable volumes yet.</div>;

  const start = Math.max(0, Math.floor(scrollTop / TREE_ROW_H) - 10);
  const end = Math.min(rows.length, start + Math.ceil(viewport / TREE_ROW_H) + 24);
  const slice = rows.slice(start, end);

  return (
    <div className="tree-wrap">
      <div className="tree-toolbar">
        <span className="tree-count">{total.toLocaleString()} entries</span>
        <div className="spacer" />
        <button className="btn small" onClick={onExpandAll} title="Expand all folders">
          Expand all
        </button>
        <button className="btn small" onClick={onCollapseAll} title="Collapse all folders">
          Collapse all
        </button>
      </div>
      <div
        className="tree-scroll"
        data-scope="tree"
        onContextMenu={(e) => openMenu(e)}
        ref={scrollerRef}
        onScroll={handleScroll}
      >
        <div className="tree-head" role="row">
          <span className="tree-head-name">Name</span>
          <span className="tree-head-size">Size</span>
          <span className="tree-head-mtime">Modified</span>
        </div>
        {rows.length === 0 ? (
          <div className="muted pad">(empty volume)</div>
        ) : (
          <div className="tree-virtual" style={{ height: rows.length * TREE_ROW_H }}>
            {slice.map((r, i) => {
              const n = r.t.node;
              const isDir = n.kind === KIND_DIR;
              const extra: MenuItem[] = [
                { label: "Copy path", onClick: () => onCopyPath(n) },
                { label: isDir ? "Download folder" : "Download file", onClick: () => onDownload(n, isDir) },
              ];
              return (
                <div
                  key={n.id}
                  className={
                    "tree-row" +
                    (cursorId === n.id ? " kbd-sel" : "") +
                    (n.deleted ? " deleted" : "")
                  }
                  style={{
                    top: (start + i) * TREE_ROW_H,
                    height: TREE_ROW_H,
                    paddingLeft: 8 + r.depth * 16,
                  }}
                  title={n.path + (n.deleted ? " [deleted]" : "")}
                  onClick={() => {
                    cursorRef.current = n.id;
                    setCursorId(n.id);
                    if (isDir) {
                      if (r.hasChildren) onToggle(n.id);
                    } else {
                      onOpenFile(n);
                    }
                  }}
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyName: n.name,
                      extra,
                    })
                  }
                >
                  <span
                    className={
                      "tree-chev" + (r.open ? " open" : "") + (r.hasChildren ? "" : " invisible")
                    }
                    aria-hidden="true"
                    onClick={(e) => {
                      if (!r.hasChildren) return;
                      e.stopPropagation();
                      onToggle(n.id);
                    }}
                  >
                    <ChevronIcon />
                  </span>
                  {isDir ? <FolderIcon /> : <FileIcon />}
                  <span className="tree-name">
                    <span className="tree-label">{n.name}</span>
                    {n.deleted && <span className="tag-del">deleted</span>}
                  </span>
                  <span className="tree-size">{isDir ? "—" : fmtSize(n.size)}</span>
                  <span className="tree-mtime" title={fmtTimeFull(n.mtime)}>
                    {fmtTime(n.mtime)}
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
});
