import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  apiText,
  token,
  type BrowseEntry,
  type BrowseResult,
  type CaseState,
  type Content,
  type DeletedFinding,
  type FlagFinding,
  type GrepResult,
  type NameFinding,
  type Node,
  type Source,
  type Tag,
  type TimelineEvent,
  type TreeResult,
  type TriageReport,
} from "./api";

const KIND_DIR = 2;

function fmtSize(n: number): string {
  if (n < 1024) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(1)} ${u[i]}`;
}

function modeString(kind: number, mode: number): string {
  const t = kind === 2 ? "d" : kind === 3 ? "l" : "-";
  const bits: [number, string][] = [
    [0o400, "r"], [0o200, "w"], [0o100, "x"],
    [0o040, "r"], [0o020, "w"], [0o010, "x"],
    [0o004, "r"], [0o002, "w"], [0o001, "x"],
  ];
  let s = t;
  bits.forEach(([b, c], i) => {
    let ch = mode & b ? c : "-";
    if (i === 2 && mode & 0o4000) ch = "s";
    if (i === 5 && mode & 0o2000) ch = "s";
    if (i === 8 && mode & 0o1000) ch = "t";
    s += ch;
  });
  return s;
}

function fmtTime(sec: number): string {
  if (!sec) return "—";
  const d = new Date(sec * 1000);
  const p = (x: number) => String(x).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

function b64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

function parentOf(p: string): string {
  if (p === "/") return "/";
  const i = p.lastIndexOf("/");
  return i <= 0 ? "/" : p.slice(0, i);
}

type TreeNode = {
  node: Node;
  children: TreeNode[];
};

type TreeBuild = {
  roots: TreeNode[];
  dirIds: number[];
  total: number;
};

type FlatRow = {
  t: TreeNode;
  depth: number;
  hasChildren: boolean;
  open: boolean;
};

const TREE_ROW_H = 27;

/// Susun daftar node flat dari DB menjadi pohon; folder selalu di atas,
/// lalu nama natural (case-insensitive). Anak yatim ditempel di root supaya
/// tetap terlihat, bukan hilang.
function buildTree(nodes: Node[]): TreeBuild {
  const items: TreeNode[] = [];
  const dirByPath = new Map<string, TreeNode>();
  for (const n of nodes) {
    if (n.name === "$OrphanFiles" || n.path === "/" || n.path.startsWith("/$OrphanFiles/")) continue;
    const tn: TreeNode = { node: n, children: [] };
    items.push(tn);
    if (n.kind === KIND_DIR && !dirByPath.has(n.path)) dirByPath.set(n.path, tn);
  }
  const roots: TreeNode[] = [];
  for (const tn of items) {
    const p = parentOf(tn.node.path);
    if (p === "/" || p === tn.node.path) {
      roots.push(tn);
      continue;
    }
    const par = dirByPath.get(p);
    if (par && par !== tn) par.children.push(tn);
    else roots.push(tn);
  }
  const sortRec = (list: TreeNode[]) => {
    list.sort((a, b) => {
      const ad = a.node.kind === KIND_DIR ? 0 : 1;
      const bd = b.node.kind === KIND_DIR ? 0 : 1;
      if (ad !== bd) return ad - bd;
      return a.node.name.localeCompare(b.node.name, undefined, { numeric: true, sensitivity: "base" });
    });
    for (const t of list) if (t.children.length) sortRec(t.children);
  };
  sortRec(roots);
  const dirIds: number[] = [];
  for (const tn of items) if (tn.node.kind === KIND_DIR) dirIds.push(tn.node.id);
  return { roots, dirIds, total: items.length };
}

function FolderIcon() {
  return (
    <svg className="ico dir" width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
      <path d="M3 5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5z" />
    </svg>
  );
}

function FileIcon() {
  return (
    <svg className="ico file" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
      <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
      <path d="M14 2v6h6" />
    </svg>
  );
}

export default function App() {
  const [st, setSt] = useState<CaseState | null>(null);
  const [sourceId, setSourceId] = useState<number | null>(null);
  const [tree, setTree] = useState<TreeBuild | null>(null);
  const [treeLoading, setTreeLoading] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());
  const [revealId, setRevealId] = useState<number | null>(null);
  const [revealSeq, setRevealSeq] = useState(0);
  const [browseOpen, setBrowseOpen] = useState(false);
  const [selected, setSelected] = useState<{ node: Node; volumeId: number } | null>(null);
  const [content, setContent] = useState<Content | null>(null);
  const [view, setView] = useState<"text" | "hex">("text");

  const [query, setQuery] = useState("");
  const [searchAll, setSearchAll] = useState(true);
  const [contentSearch, setContentSearch] = useState(false);
  const [searchRes, setSearchRes] = useState<Node[] | null>(null);

  const [panel, setPanel] = useState<"browse" | "timeline" | "tags" | "triage" | "report">("browse");
  const [timeline, setTimeline] = useState<TimelineEvent[] | null>(null);
  const [tagsList, setTagsList] = useState<Tag[] | null>(null);

  const [triageRes, setTriageRes] = useState<TriageReport | null>(null);
  const [triageBusy, setTriageBusy] = useState(false);
  const [triageQuick, setTriageQuick] = useState(false);
  const [triageAll, setTriageAll] = useState(true);

  const [reportFormat, setReportFormat] = useState<"md" | "html" | "json">("html");
  const [reportQuick, setReportQuick] = useState(false);
  const [reportAll, setReportAll] = useState(true);
  const [reportPreview, setReportPreview] = useState<string | null>(null);
  const [reportBusy, setReportBusy] = useState(false);

  const [unlockPass, setUnlockPass] = useState("");
  const [unlocking, setUnlocking] = useState(false);
  const [addPass, setAddPass] = useState("");

  const [grepMode, setGrepMode] = useState(false);
  const [grepPattern, setGrepPattern] = useState("");
  const [grepCtf, setGrepCtf] = useState(true);
  const [grepAll, setGrepAll] = useState(true);
  const [grepRes, setGrepRes] = useState<GrepResult | null>(null);
  const [grepBusy, setGrepBusy] = useState(false);

  const [addPath, setAddPath] = useState("");
  const [adding, setAdding] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const contentReq = useRef(0);

  const refresh = useCallback(async (pick?: number) => {
    try {
      const s = await api<CaseState>("/api/state");
      setSt(s);
      setSourceId((prev) => pick ?? prev ?? s.sources[0]?.id ?? null);
    } catch (e) {
      setErr(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Server mengirim event saat source selesai/gagal diindeks (dari tab lain
  // atau request yang masih berjalan) -> muat ulang daftar source.
  useEffect(() => {
    if (!token) return;
    const es = new EventSource(`/api/events?token=${encodeURIComponent(token)}`);
    const onChange = () => void refresh();
    es.addEventListener("change", onChange);
    return () => {
      es.removeEventListener("change", onChange);
      es.close();
    };
  }, [refresh]);

  const src: Source | null = st?.sources.find((s) => s.id === sourceId) ?? null;
  const volume = src?.volumes[0] ?? null;

  const pickSource = useCallback((id: number) => {
    if (id === sourceId) return;
    setSourceId(id);
    setCollapsed(new Set());
    setSelected(null);
    setContent(null);
    setQuery("");
    setSearchRes(null);
    setGrepMode(false);
    setGrepRes(null);
    setPanel("browse");
  }, [sourceId]);

  // Muat seluruh pohon satu volume sekaligus supaya semua folder/file
  // langsung terlihat di tree (tanpa klik satu per satu).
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
        setTree(buildTree(r.nodes));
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
    // volume?.fs_type / stats.total berubah setelah unlock LUKS (id tetap),
    // jadi ikut jadi dependency agar tree di-refresh.
  }, [volume?.id, volume?.fs_type, volume?.stats.total]);

  // pencarian nama (debounce)
  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setSearchRes(null);
      return;
    }
    const t = setTimeout(async () => {
      try {
        const params = new URLSearchParams({ q, limit: "200" });
        if (contentSearch) {
          if (!searchAll && volume) params.set("volume_id", String(volume.id));
          const r = await api<{ results: Node[] }>(`/api/search-content?${params.toString()}`);
          setSearchRes(r.results);
        } else {
          if (!searchAll && volume) params.set("volume_id", String(volume.id));
          else params.set("all", "true");
          const r = await api<{ results: Node[] }>(`/api/search?${params.toString()}`);
          setSearchRes(r.results.filter((n) => n.name !== "$OrphanFiles"));
        }
      } catch (e) {
        setErr(String(e));
      }
    }, 220);
    return () => clearTimeout(t);
  }, [query, searchAll, contentSearch, volume?.id]);

  // Muat timeline / daftar tag saat panel dibuka atau case berubah.
  useEffect(() => {
    if (panel === "timeline") {
      api<{ events: TimelineEvent[] }>("/api/timeline?limit=500")
        .then((r) => setTimeline(r.events))
        .catch((e) => setErr(String(e)));
    } else if (panel === "tags") {
      api<{ tags: Tag[] }>("/api/tags")
        .then((r) => setTagsList(r.tags))
        .catch((e) => setErr(String(e)));
    }
  }, [panel, st]);

  const selectFile = useCallback(
    async (node: Node, volumeId: number) => {
      setSelected({ node, volumeId });
      setContent(null);
      setView("text");
      const reqId = ++contentReq.current;
      try {
        const c = await api<Content>(
          `/api/content?volume_id=${volumeId}&path=${encodeURIComponent(node.path)}`
        );
        if (reqId !== contentReq.current) return;
        setContent(c);
        setView(c.preview === "hex" ? "hex" : "text");
      } catch (e) {
        if (reqId === contentReq.current) setErr(String(e));
      }
    },
    []
  );

  const openEntry = useCallback(
    (n: Node, volumeId: number, sourceOfNode?: number) => {
      if (sourceOfNode && sourceOfNode !== sourceId) setSourceId(sourceOfNode);
      setPanel("browse");
      setRevealId(n.id || null);
      setRevealSeq((v) => v + 1);
      if (n.kind !== KIND_DIR) {
        void selectFile(n, volumeId);
      }
    },
    [selectFile, sourceId]
  );

  // Klik file di tree: pilih untuk preview tanpa menggulir ulang tree.
  const openTreeFile = useCallback(
    (n: Node) => {
      if (!volume) return;
      setPanel("browse");
      void selectFile(n, volume.id);
    },
    [volume, selectFile]
  );

  const addTag = useCallback(
    async (nodeId: number, label: string) => {
      try {
        const t = await api<Tag>("/api/tags", {
          method: "POST",
          body: JSON.stringify({ node_id: nodeId, label }),
        });
        setContent((c) =>
          c && c.node.id === nodeId
            ? { ...c, tags: [...c.tags.filter((x) => x.label !== t.label), { ...t, node_id: nodeId }] }
            : c
        );
        setTagsList(null);
      } catch (e) {
        setErr(String(e));
      }
    },
    []
  );

  const removeTag = useCallback(async (tagId: number) => {
    try {
      await api<{ removed: number }>(`/api/tags/${tagId}`, { method: "DELETE" });
      setContent((c) => (c ? { ...c, tags: c.tags.filter((t) => t.id !== tagId) } : c));
      setTagsList(null);
    } catch (e) {
      setErr(String(e));
    }
  }, []);

  const runGrep = useCallback(async () => {
    const pat = grepPattern.trim();
    if (!pat && !grepCtf) return;
    setGrepBusy(true);
    setGrepMode(true);
    setGrepRes(null);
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
      setErr(String(e));
    } finally {
      setGrepBusy(false);
    }
  }, [grepPattern, grepCtf, grepAll, volume]);

  const addSource = useCallback(async () => {
    const p = addPath.trim();
    if (!p) return;
    setAdding(true);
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
      setErr(String(e));
    } finally {
      setAdding(false);
    }
  }, [addPath, addPass, refresh]);

  const unlockVolume = useCallback(
    async (volumeId: number) => {
      if (!unlockPass) {
        setErr("Passphrase LUKS kosong");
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
        setErr(String(e));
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
    } catch (e) {
      setErr(String(e));
    } finally {
      setTriageBusy(false);
    }
  }, [triageQuick, triageAll, sourceId]);

  const runReport = useCallback(async () => {
    setReportBusy(true);
    try {
      const params = new URLSearchParams({ format: reportFormat, quick: String(reportQuick) });
      if (!reportAll && sourceId) params.set("source_id", String(sourceId));
      const r = await apiText(`/api/report?${params.toString()}`);
      setReportPreview(r.text);
    } catch (e) {
      setErr(String(e));
    } finally {
      setReportBusy(false);
    }
  }, [reportFormat, reportQuick, reportAll, sourceId]);

  const downloadReport = useCallback(() => {
    if (reportPreview === null) return;
    const mime =
      reportFormat === "html" ? "text/html" : reportFormat === "json" ? "application/json" : "text/markdown";
    const blob = new Blob([reportPreview], { type: `${mime};charset=utf-8` });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `laporan.forlite.${reportFormat === "md" ? "md" : reportFormat}`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  }, [reportPreview, reportFormat]);

  const openFinding = useCallback(
    (source_id: number, volume_id: number, path: string, node_id: number | undefined, deleted: boolean) => {
      const name = path.split("/").pop() || path;
      openEntry(
        {
          id: node_id ?? 0,
          inode: 0,
          name,
          path,
          kind: 1,
          size: 0,
          mode: 0,
          uid: 0,
          gid: 0,
          mtime: 0,
          deleted,
          volume_id,
          source_id,
        },
        volume_id,
        source_id
      );
    },
    [openEntry]
  );

  const centerMode: "grep" | "search" | "browse" | "timeline" | "tags" | "triage" | "report" = grepMode
    ? "grep"
    : query.trim()
      ? "search"
      : panel;

  const viewLabel =
    centerMode === "browse"
      ? src
        ? `${src.path.split("/").pop() || src.path}${volume?.label ? ` · ${volume.label}` : ""}`
        : "Browse"
      : centerMode === "search"
        ? "Hasil pencarian"
        : centerMode === "timeline"
          ? "Timeline"
          : centerMode === "tags"
            ? "Tag bukti"
            : centerMode === "triage"
              ? "Triage CTF"
              : centerMode === "report"
                ? "Report case"
                : "Grep byte mentah";

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <span className="brand-mark">◈</span> forlite
        </div>
        <div className="case-path" title={st?.case ?? ""}>
          {st?.case ?? ""}
        </div>
        <div className="spacer" />
        <button
          className={"btn " + (!grepMode && panel === "timeline" ? "btn-active" : "")}
          onClick={() => {
            setGrepMode(false);
            setQuery("");
            setPanel(panel === "timeline" ? "browse" : "timeline");
          }}
          title="Timeline semua file (mtime)"
        >
          Timeline
        </button>
        <button
          className={"btn " + (!grepMode && panel === "tags" ? "btn-active" : "")}
          onClick={() => {
            setGrepMode(false);
            setQuery("");
            setPanel(panel === "tags" ? "browse" : "tags");
          }}
          title="Daftar tag bukti"
        >
          Tags
        </button>
        <button
          className={"btn " + (!grepMode && panel === "triage" ? "btn-active" : "")}
          onClick={() => {
            setGrepMode(false);
            setQuery("");
            setPanel(panel === "triage" ? "browse" : "triage");
          }}
          title="Triage CTF: flag, nama mencurigakan, file terhapus"
        >
          Triage
        </button>
        <button
          className={"btn " + (!grepMode && panel === "report" ? "btn-active" : "")}
          onClick={() => {
            setGrepMode(false);
            setQuery("");
            setPanel(panel === "report" ? "browse" : "report");
          }}
          title="Buat laporan case (Markdown/HTML/JSON)"
        >
          Report
        </button>
        <button
          className={"btn " + (grepMode ? "btn-active" : "")}
          onClick={() => setGrepMode((v) => !v)}
          title="Cari byte mentah di seluruh image"
        >
          Grep
        </button>
      </header>

      <div className="body">
        <aside className="sidebar">
          <div className="add-box">
            <div className="side-title">TAMBAH DATA SOURCE</div>
            <div className="path-pick-row">
              <input
                className="input"
                placeholder="/path/ke/image.img"
                value={addPath}
                onChange={(e) => setAddPath(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addSource();
                }}
                disabled={adding}
              />
              <button
                className="btn browse-btn"
                onClick={() => setBrowseOpen(true)}
                title="Buka dialog browse path file di filesystem"
                disabled={adding}
              >
                Browse…
              </button>
            </div>
            <input
              className="input"
              type="password"
              placeholder="passphrase LUKS (opsional)"
              value={addPass}
              onChange={(e) => setAddPass(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void addSource();
              }}
              disabled={adding}
            />
            <button className="btn btn-primary wide" onClick={() => void addSource()} disabled={adding}>
              {adding ? "Mengindeks…" : "Tambah & index"}
            </button>
          </div>

          <div className="side-title sources-title">
            <span>SOURCES</span>
            <span className="sources-count">{st?.sources.length ?? 0}</span>
          </div>
          <div className="source-list">
            {(st?.sources ?? []).map((s) => {
              const v = s.volumes[0];
              return (
                <button
                  key={s.id}
                  className={"source " + (s.id === sourceId ? "active" : "")}
                  onClick={() => pickSource(s.id)}
                  title={s.path}
                >
                  <div className="source-name">
                    <span className="badge">{s.format}</span>
                    {s.path.split("/").pop() || s.path}
                  </div>
                  <div className="source-meta">
                    {s.state === "ready" && v
                      ? `${v.fs_type}${v.label ? " · " + v.label : ""} · ${v.stats.total.toLocaleString()} entry`
                      : s.state}
                    {v?.luks_locked ? " · terkunci" : ""}
                    {v && v.stats.deleted > 0 ? ` · ${v.stats.deleted} deleted` : ""}
                  </div>
                </button>
              );
            })}
            {(st?.sources ?? []).length === 0 && (
              <div className="muted small pad-side">Belum ada source.</div>
            )}
          </div>

          <div className="side-foot">
            <div className="muted small">forlite M3 · lokal 127.0.0.1</div>
          </div>
        </aside>

        <main className="center">
          <div className="pathbar">
            <div className="pathbar-label" title={centerMode === "browse" ? src?.path ?? "" : viewLabel}>
              {viewLabel}
            </div>
            <div className="spacer" />
            <input
              className="input search"
              placeholder={contentSearch ? "cari isi file (FTS5)…" : "cari nama file…"}
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                if (e.target.value) setGrepMode(false);
              }}
            />
            <label className="chk" title="Cari isi teks file (indeks FTS5)">
              <input
                type="checkbox"
                checked={contentSearch}
                onChange={(e) => setContentSearch(e.target.checked)}
              />
              isi
            </label>
            <label className="chk" title="Cari di semua source">
              <input type="checkbox" checked={searchAll} onChange={(e) => setSearchAll(e.target.checked)} />
              semua
            </label>
          </div>

          {centerMode === "grep" && (
            <div className="grepbar">
              <input
                className="input"
                placeholder="pola literal, mis. password"
                value={grepPattern}
                onChange={(e) => setGrepPattern(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void runGrep();
                }}
                autoFocus
              />
              <label className="chk">
                <input type="checkbox" checked={grepCtf} onChange={(e) => setGrepCtf(e.target.checked)} />
                pola CTF
              </label>
              <label className="chk">
                <input type="checkbox" checked={grepAll} onChange={(e) => setGrepAll(e.target.checked)} />
                semua source
              </label>
              <button className="btn btn-primary" onClick={() => void runGrep()} disabled={grepBusy}>
                {grepBusy ? "Scanning…" : "Scan image"}
              </button>
            </div>
          )}

          {volume?.luks && (volume.luks_locked || !volume.key_in_memory) && (
            <div className="unlock-box">
              <div>
                <b>
                  LUKS{volume.luks.version} · {volume.luks.cipher}-{volume.luks.mode}
                </b>
                {volume.luks_locked
                  ? " — volume terkunci. Masukkan passphrase untuk membuka & mengindeks isinya."
                  : " — volume sudah terbuka di DB, tapi kuncinya tidak ada di memori server. Masukkan passphrase untuk membaca."}
              </div>
              <div className="unlock-row">
                <input
                  className="input"
                  type="password"
                  placeholder="passphrase LUKS"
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
                  {unlocking ? "Membuka…" : volume.luks_locked ? "Buka & index" : "Muat kunci"}
                </button>
              </div>
            </div>
          )}

          {centerMode === "grep" ? (
            <GrepView res={grepRes} busy={grepBusy} onClose={() => setGrepMode(false)} />
          ) : centerMode === "timeline" ? (
            <TimelineView
              events={timeline}
              onOpen={(ev) =>
                openEntry(
                  {
                    id: ev.node_id,
                    inode: ev.inode,
                    name: ev.name,
                    path: ev.path,
                    kind: ev.kind,
                    size: ev.size,
                    mode: ev.mode,
                    uid: ev.uid,
                    gid: ev.gid,
                    mtime: ev.mtime,
                    deleted: ev.deleted,
                    volume_id: ev.volume_id,
                    source_id: ev.source_id,
                  },
                  ev.volume_id,
                  ev.source_id
                )
              }
            />
          ) : centerMode === "tags" ? (
            <TagsView
              tags={tagsList}
              onOpen={(t) =>
                openEntry(
                  {
                    id: t.node_id,
                    inode: 0,
                    name: t.name ?? t.path ?? "",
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
                  },
                  t.volume_id ?? 0,
                  t.source_id
                )
              }
            />
          ) : centerMode === "triage" ? (
            <TriageView
              res={triageRes}
              busy={triageBusy}
              quick={triageQuick}
              setQuick={setTriageQuick}
              all={triageAll}
              setAll={setTriageAll}
              onRun={() => void runTriage()}
              onOpenFinding={openFinding}
            />
          ) : centerMode === "report" ? (
            <ReportView
              format={reportFormat}
              setFormat={setReportFormat}
              quick={reportQuick}
              setQuick={setReportQuick}
              all={reportAll}
              setAll={setReportAll}
              preview={reportPreview}
              busy={reportBusy}
              onRun={() => void runReport()}
              onDownload={downloadReport}
            />
          ) : centerMode === "search" ? (
            <SearchView results={searchRes} onOpen={(n) => openEntry(n, n.volume_id ?? volume?.id ?? 0, n.source_id)} />
          ) : !volume ? (
            <div className="empty">
              <h2>Belum ada evidence</h2>
              <p>Pilih file image lewat tombol Browse di kiri atas. Langsung diindeks, tanpa langkah host.</p>
              <button className="btn btn-primary" onClick={() => setBrowseOpen(true)}>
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
              onToggle={(id) =>
                setCollapsed((prev) => {
                  const next = new Set(prev);
                  if (next.has(id)) next.delete(id);
                  else next.add(id);
                  return next;
                })
              }
              onExpandAll={() => setCollapsed(new Set())}
              onCollapseAll={() => setCollapsed(new Set(tree?.dirIds ?? []))}
              onExpandIds={(ids) =>
                setCollapsed((prev) => {
                  if (!ids.some((id) => prev.has(id))) return prev;
                  const next = new Set(prev);
                  for (const id of ids) next.delete(id);
                  return next;
                })
              }
              selectedId={selected?.node.id}
              onOpenFile={openTreeFile}
              revealId={revealId}
              revealSeq={revealSeq}
            />
          )}
        </main>

        <aside className="preview">
          {selected ? (
            <Preview
              key={selected.node.id}
              sel={selected}
              content={content}
              view={view}
              setView={setView}
              onAddTag={addTag}
              onRemoveTag={removeTag}
            />
          ) : (
            <div className="preview-empty">
              <div className="muted">Pilih file untuk melihat isinya.</div>
            </div>
          )}
        </aside>
      </div>

      {browseOpen && (
        <BrowseDialog
          initialPath={addPath.trim()}
          onClose={() => setBrowseOpen(false)}
          onPick={(p) => {
            setAddPath(p);
            setBrowseOpen(false);
          }}
        />
      )}

      {err && (
        <div className="toast" onClick={() => setErr(null)} title="klik untuk menutup">
          {err}
        </div>
      )}
    </div>
  );
}

function SearchView({ results, onOpen }: { results: Node[] | null; onOpen: (n: Node) => void }) {
  if (results === null) return <div className="muted pad">Mencari…</div>;
  if (results.length === 0) return <div className="muted pad">Tidak ada nama/path yang cocok.</div>;
  return (
    <div className="tablewrap">
      <div className="result-head">{results.length} hasil</div>
      <table className="tbl">
        <colgroup>
          <col />
          <col className="col-size" />
          <col className="col-src" />
        </colgroup>
        <thead>
          <tr>
            <th>Path</th>
            <th className="num">Ukuran</th>
            <th>Source</th>
          </tr>
        </thead>
        <tbody>
          {results.map((n) => (
            <tr key={`${n.source_id}-${n.id}`} className={"row" + (n.deleted ? " deleted" : "")} onClick={() => onOpen(n)}>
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
          ))}
        </tbody>
      </table>
    </div>
  );
}

function TimelineView({ events, onOpen }: { events: TimelineEvent[] | null; onOpen: (ev: TimelineEvent) => void }) {
  if (events === null) return <div className="muted pad">Memuat timeline…</div>;
  if (events.length === 0)
    return <div className="muted pad">Belum ada file dengan mtime (atau semua terhapus/di luar rentang).</div>;
  return (
    <div className="tablewrap">
      <div className="result-head">{events.length} kejadian (mtime terbaru dulu)</div>
      <table className="tbl timeline-tbl">
        <colgroup>
          <col className="col-time" />
          <col />
          <col className="col-size" />
          <col className="col-src" />
        </colgroup>
        <thead>
          <tr>
            <th>Waktu</th>
            <th>Nama / Path</th>
            <th className="num">Ukuran</th>
            <th>Source</th>
          </tr>
        </thead>
        <tbody>
          {events.map((ev) => (
            <tr
              key={`${ev.volume_id}-${ev.node_id}`}
              className={"row" + (ev.deleted ? " deleted" : "")}
              onClick={() => onOpen(ev)}
            >
              <td className="mono nowrap tl-time">{fmtTime(ev.mtime)}</td>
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
          ))}
        </tbody>
      </table>
    </div>
  );
}

function TagsView({ tags, onOpen }: { tags: Tag[] | null; onOpen: (t: Tag) => void }) {
  if (tags === null) return <div className="muted pad">Memuat tag…</div>;
  if (tags.length === 0)
    return <div className="muted pad">Belum ada tag. Beri tag dari panel preview file.</div>;
  return (
    <div className="tablewrap">
      <div className="result-head">{tags.length} tag</div>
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
          {tags.map((t) => (
            <tr
              key={t.id}
              className={"row" + (t.deleted ? " deleted" : "")}
              onClick={() => onOpen(t)}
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
          ))}
        </tbody>
      </table>
    </div>
  );
}

function GrepView({ res, busy, onClose }: { res: GrepResult | null; busy: boolean; onClose: () => void }) {
  if (busy) return <div className="muted pad">Scanning byte mentah… (paralel di semua core)</div>;
  if (!res) return <div className="muted pad">Masukkan pola lalu klik “Scan image”.</div>;
  return (
    <div className="grep-results">
      {res.sources.map((s, i) => (
        <div key={i} className="grep-src">
          <div className="grep-head">
            <span className="mono">{s.work_path}</span>
            <span className="muted small">
              {fmtSize(s.bytes)} · {s.elapsed_ms} ms · {s.mb_per_s.toFixed(0)} MB/s · {s.hits.length} hit
              {s.truncated ? " (dipotong)" : ""}
            </span>
          </div>
          {s.hits.length === 0 && <div className="muted pad small">(tidak ada match)</div>}
          {s.hits.map((h, j) => (
            <div key={j} className="hit">
              <span className="hit-off">0x{h.offset.toString(16)}</span>
              <span className="hit-pat">{h.pattern_text}</span>
              <code className="hit-ctx">{h.context}</code>
            </div>
          ))}
        </div>
      ))}
      <button className="btn small" onClick={onClose}>
        tutup hasil
      </button>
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

function TriageView({
  res,
  busy,
  quick,
  setQuick,
  all,
  setAll,
  onRun,
  onOpenFinding,
}: {
  res: TriageReport | null;
  busy: boolean;
  quick: boolean;
  setQuick: (v: boolean) => void;
  all: boolean;
  setAll: (v: boolean) => void;
  onRun: () => void;
  onOpenFinding: (
    source_id: number,
    volume_id: number,
    path: string,
    node_id: number | undefined,
    deleted: boolean
  ) => void;
}) {
  const openFlag = (f: FlagFinding) => {
    const loc = f.locations.find((l) => l.path) ?? (f.path ? undefined : undefined);
    const path = f.path ?? loc?.path;
    const node_id = f.node_id ?? loc?.node_id;
    if (path) onOpenFinding(f.source_id, f.volume_id, path, node_id, f.deleted);
  };
  const openName = (n: NameFinding) => onOpenFinding(n.source_id, n.volume_id, n.path, n.node_id, n.deleted);
  const openDeleted = (d: DeletedFinding) => onOpenFinding(d.source_id, d.volume_id, d.path, d.node_id, true);
  return (
    <div className="triage-wrap">
      <div className="triage-toolbar">
        <label className="chk" title="Scan byte logical volume (termasuk slack/LUKS/VDI/VMDK/LVM)">
          <input type="checkbox" checked={!quick} onChange={(e) => setQuick(!e.target.checked)} />
          scan byte volume
        </label>
        <label className="chk" title="Cari di semua source">
          <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} />
          semua source
        </label>
        <div className="spacer" />
        <button className="btn btn-primary" onClick={onRun} disabled={busy}>
          {busy ? "Triage…" : "Jalankan triage"}
        </button>
      </div>
      {!res ? (
        <div className="muted pad">Klik “Jalankan triage” untuk mencari flag, nama mencurigakan, dan file terhapus.</div>
      ) : (
        <div className="triage-body">
          <div className="triage-stats muted small">
            {res.stats.volumes_scanned} volume dipindai · {res.stats.volumes_skipped} dilewati · {res.stats.files_scanned} file (
            {fmtSize(res.stats.bytes_file_scanned)}) · {fmtSize(res.stats.bytes_raw_scanned)} byte volume · {res.stats.elapsed_ms} ms
            {res.quick ? " · quick" : ""}
          </div>
          {res.notes.length > 0 && (
            <div className="triage-notes">
              {res.notes.map((n, i) => (
                <div key={i} className="note">
                  {n}
                </div>
              ))}
            </div>
          )}
          <div className="triage-sec">
            <h3>Flag ({res.flags.length})</h3>
            {res.flags.length === 0 && <div className="muted small pad">(tidak ada flag ditemukan)</div>}
            {res.flags.map((f, i) => (
              <div
                key={`${f.value}-${i}`}
                className={"triage-row" + (f.path ? " clickable" : "")}
                onClick={() => openFlag(f)}
                title={f.path ? "klik untuk membuka file" : ""}
              >
                <code className="flag-val">{f.value}</code>
                <span className="muted small">{flagLocationText(f)}</span>
              </div>
            ))}
          </div>
          <div className="triage-sec">
            <h3>Temuan lain ({res.suspicious.length})</h3>
            {res.suspicious.length === 0 && <div className="muted small pad">(tidak ada nama mencurigakan)</div>}
            {res.suspicious.map((n, i) => (
              <div key={`${n.node_id}-${i}`} className="triage-row clickable" onClick={() => openName(n)} title="klik untuk membuka file">
                <span className="reason-chip">{n.reason}</span>
                <span className="mono small">
                  src{n.source_id}:{n.path}
                </span>
                {n.deleted && <span className="tag-del">deleted</span>}
                <span className="muted small">{fmtSize(n.size)}</span>
              </div>
            ))}
          </div>
          <div className="triage-sec">
            <h3>File terhapus ({res.deleted.length})</h3>
            {res.deleted.length === 0 && <div className="muted small pad">(tidak ada file terhapus)</div>}
            {res.deleted.map((d, i) => (
              <div key={`${d.node_id}-${i}`} className="triage-row clickable" onClick={() => openDeleted(d)} title="klik untuk membuka file">
                <span className="mono small">
                  src{d.source_id}:{d.path}
                </span>
                <span className="muted small">
                  {fmtSize(d.size)} · {fmtTime(d.mtime)}
                </span>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

function ReportView({
  format,
  setFormat,
  quick,
  setQuick,
  all,
  setAll,
  preview,
  busy,
  onRun,
  onDownload,
}: {
  format: "md" | "html" | "json";
  setFormat: (v: "md" | "html" | "json") => void;
  quick: boolean;
  setQuick: (v: boolean) => void;
  all: boolean;
  setAll: (v: boolean) => void;
  preview: string | null;
  busy: boolean;
  onRun: () => void;
  onDownload: () => void;
}) {
  return (
    <div className="report-wrap">
      <div className="triage-toolbar">
        <select className="input" value={format} onChange={(e) => setFormat(e.target.value as "md" | "html" | "json")}>
          <option value="html">HTML</option>
          <option value="md">Markdown</option>
          <option value="json">JSON</option>
        </select>
        <label className="chk" title="Triage cepat tanpa scan byte volume">
          <input type="checkbox" checked={quick} onChange={(e) => setQuick(e.target.checked)} />
          triage cepat
        </label>
        <label className="chk" title="Sertakan semua source">
          <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} />
          semua source
        </label>
        <div className="spacer" />
        <button className="btn btn-primary" onClick={onRun} disabled={busy}>
          {busy ? "Membuat…" : "Buat laporan"}
        </button>
        <button className="btn" onClick={onDownload} disabled={preview === null}>
          Unduh
        </button>
      </div>
      {preview === null ? (
        <div className="muted pad">Pilih format lalu klik “Buat laporan”. Laporan memuat ringkasan source/volume, tag, timeline, dan triage.</div>
      ) : format === "html" ? (
        <iframe className="report-frame" title="Laporan" sandbox="" srcDoc={preview} />
      ) : (
        <pre className="report-pre">{preview}</pre>
      )}
    </div>
  );
}

function flattenTree(roots: TreeNode[], collapsed: Set<number>): FlatRow[] {
  const out: FlatRow[] = [];
  const stack: { t: TreeNode; depth: number }[] = [];
  for (let i = roots.length - 1; i >= 0; i--) stack.push({ t: roots[i], depth: 0 });
  while (stack.length) {
    const cur = stack.pop()!;
    const hasChildren = cur.t.children.length > 0;
    const open = hasChildren && !collapsed.has(cur.t.node.id);
    out.push({ t: cur.t, depth: cur.depth, hasChildren, open });
    if (open) {
      for (let i = cur.t.children.length - 1; i >= 0; i--) {
        stack.push({ t: cur.t.children[i], depth: cur.depth + 1 });
      }
    }
  }
  return out;
}

function TreeView({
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
  onOpenFile: (n: Node) => void;
  revealId: number | null;
  revealSeq: number;
}) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(640);
  const rows = useMemo(() => (roots ? flattenTree(roots, collapsed) : []), [roots, collapsed]);
  const rowsRef = useRef<FlatRow[]>(rows);
  rowsRef.current = rows;
  const lastReveal = useRef(0);

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    const update = () => setViewport(el.clientHeight || 640);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [roots === null]);

  // Saat reveal dari search/timeline/triage: buka hanya leluhur target,
  // lalu gulir baris target ke tengah tanpa mengganggu collapse lain.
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

  if (loading) return <div className="muted pad">Memuat pohon direktori…</div>;
  if (!roots) return <div className="muted pad">Belum ada volume yang bisa dibaca.</div>;

  const start = Math.max(0, Math.floor(scrollTop / TREE_ROW_H) - 10);
  const end = Math.min(rows.length, start + Math.ceil(viewport / TREE_ROW_H) + 24);
  const slice = rows.slice(start, end);

  return (
    <div className="tree-wrap">
      <div className="tree-toolbar">
        <span className="tree-count">{total.toLocaleString()} entri</span>
        <div className="spacer" />
        <button className="btn small" onClick={onExpandAll} title="Buka semua folder">
          Buka semua
        </button>
        <button className="btn small" onClick={onCollapseAll} title="Tutup semua folder">
          Tutup semua
        </button>
      </div>
      <div
        className="tree-scroll"
        ref={scrollerRef}
        onScroll={(e) => setScrollTop((e.target as HTMLDivElement).scrollTop)}
      >
        {rows.length === 0 ? (
          <div className="muted pad">(volume kosong)</div>
        ) : (
          <div className="tree-virtual" style={{ height: rows.length * TREE_ROW_H }}>
            {slice.map((r, i) => {
              const n = r.t.node;
              const isDir = n.kind === KIND_DIR;
              return (
                <div
                  key={n.id}
                  className={
                    "tree-row" +
                    (selectedId === n.id ? " selected" : "") +
                    (n.deleted ? " deleted" : "")
                  }
                  style={{
                    top: (start + i) * TREE_ROW_H,
                    height: TREE_ROW_H,
                    paddingLeft: 8 + r.depth * 16,
                  }}
                  title={n.path + (n.deleted ? " [deleted]" : "")}
                  onClick={() => {
                    if (isDir) {
                      if (r.hasChildren) onToggle(n.id);
                    } else {
                      onOpenFile(n);
                    }
                  }}
                >
                  <span
                    className={
                      "tree-chev" + (r.open ? " open" : "") + (r.hasChildren ? "" : " invisible")
                    }
                    onClick={(e) => {
                      if (!r.hasChildren) return;
                      e.stopPropagation();
                      onToggle(n.id);
                    }}
                  >
                    ▸
                  </span>
                  {isDir ? <FolderIcon /> : <FileIcon />}
                  <span className="tree-name">{n.name}</span>
                  {n.deleted && <span className="tag-del">deleted</span>}
                  {!isDir && <span className="tree-size">{fmtSize(n.size)}</span>}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

function BrowseDialog({
  initialPath,
  onClose,
  onPick,
}: {
  initialPath: string;
  onClose: () => void;
  onPick: (p: string) => void;
}) {
  const [data, setData] = useState<BrowseResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [pathInput, setPathInput] = useState(initialPath);
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [picked, setPicked] = useState<BrowseEntry | null>(null);
  const req = useRef(0);

  const load = useCallback(async (p: string) => {
    const id = ++req.current;
    setLoading(true);
    setError(null);
    try {
      const r = await api<BrowseResult>(`/api/browse?path=${encodeURIComponent(p)}`);
      if (id !== req.current) return;
      setData(r);
      setPathInput(r.path);
      setPicked(null);
      setFilter("");
    } catch (e) {
      if (id === req.current) setError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      if (id === req.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(initialPath);
  }, [initialPath, load]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const entries = useMemo(() => {
    if (!data) return [];
    const q = filter.trim().toLowerCase();
    return data.entries.filter((e) => {
      if (e.hidden && !showHidden) return false;
      if (q && !e.name.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [data, filter, showHidden]);

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal browse-modal" role="dialog" aria-modal="true" aria-label="Pilih file evidence">
        <div className="modal-head">
          <h3>Pilih file atau folder evidence</h3>
          <div className="spacer" />
          <button className="btn small" onClick={onClose}>
            tutup
          </button>
        </div>
        <div className="browse-pathrow">
          <button
            className="btn small"
            disabled={!data?.parent}
            onClick={() => data?.parent && void load(data.parent)}
            title="Naik satu folder"
          >
            ↑
          </button>
          <input
            className="input"
            value={pathInput}
            onChange={(e) => setPathInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void load(pathInput);
            }}
            placeholder="/path/ke/folder-atau-image"
            spellCheck={false}
          />
          <button className="btn" onClick={() => void load(pathInput)} disabled={loading}>
            Buka
          </button>
        </div>
        {error && <div className="browse-err">{error}</div>}
        <div className="browse-body">
          <div className="browse-side">
            <div className="browse-side-title">LOKASI CEPAT</div>
            {(data?.shortcuts ?? []).map((sc) => (
              <button
                key={sc.path}
                className="browse-sc"
                title={sc.path}
                onClick={() => void load(sc.path)}
              >
                {sc.name}
              </button>
            ))}
          </div>
          <div className="browse-main">
            <div className="browse-tools">
              <input
                className="input"
                placeholder="filter nama di folder ini…"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                autoFocus
              />
              <label className="chk">
                <input
                  type="checkbox"
                  checked={showHidden}
                  onChange={(e) => setShowHidden(e.target.checked)}
                />
                hidden
              </label>
            </div>
            <div className="browse-list">
              {loading && <div className="muted pad">Membaca folder…</div>}
              {!loading &&
                entries.map((e) => (
                  <div
                    key={e.path}
                    className={
                      "browse-row" +
                      (e.is_dir ? " dir" : "") +
                      (picked?.path === e.path ? " selected" : "") +
                      (e.hidden ? " hidden-row" : "")
                    }
                    title={e.path}
                    onClick={() => {
                      if (e.is_dir) void load(e.path);
                      else setPicked(e);
                    }}
                    onDoubleClick={() => {
                      if (!e.is_dir) onPick(e.path);
                    }}
                  >
                    {e.is_dir ? <FolderIcon /> : <FileIcon />}
                    <span className="bname">
                      {e.name}
                      {e.symlink && <span className="bmuted"> · link</span>}
                    </span>
                    {e.is_image && <span className="btag">image</span>}
                    {!e.is_dir && <span className="bsize">{fmtSize(e.size)}</span>}
                  </div>
                ))}
              {!loading && entries.length === 0 && (
                <div className="muted pad">
                  {data && data.entries.length > 0 ? "(tidak ada yang cocok dengan filter)" : "(folder kosong)"}
                </div>
              )}
              {data?.truncated && (
                <div className="muted pad small">Terlalu banyak entri; daftar dipotong 5000 item.</div>
              )}
            </div>
          </div>
        </div>
        <div className="browse-foot">
          <div className="browse-chosen" title={picked?.path ?? data?.path ?? ""}>
            {picked ? picked.path : data ? `Folder: ${data.path}` : ""}
          </div>
          <button
            className="btn"
            disabled={!data}
            onClick={() => data && onPick(data.path)}
            title="Pakai folder yang sedang dibuka"
          >
            Pilih folder ini
          </button>
          <button
            className="btn btn-primary"
            disabled={!picked}
            onClick={() => picked && onPick(picked.path)}
            title="Pakai file yang dipilih (atau klik ganda file)"
          >
            Pilih file
          </button>
        </div>
      </div>
    </div>
  );
}

function Preview({
  sel,
  content,
  view,
  setView,
  onAddTag,
  onRemoveTag,
}: {
  sel: { node: Node; volumeId: number };
  content: Content | null;
  view: "text" | "hex";
  setView: (v: "text" | "hex") => void;
  onAddTag: (nodeId: number, label: string) => void;
  onRemoveTag: (tagId: number) => void;
}) {
  const n = content?.node ?? sel.node;
  const [tagInput, setTagInput] = useState("");
  const tags = content?.tags ?? [];

  const bytes = useMemo(() => (content ? b64ToBytes(content.data_base64) : null), [content]);

  const text = useMemo(() => {
    if (!bytes) return "";
    return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
  }, [bytes]);

  const hexRows = useMemo(() => {
    if (!bytes) return [];
    const limit = Math.min(bytes.length, 16 * 1024);
    const rows: { off: string; hex: string; ascii: string }[] = [];
    for (let o = 0; o < limit; o += 16) {
      const chunk = bytes.subarray(o, Math.min(o + 16, limit));
      let hex = "";
      let ascii = "";
      for (let i = 0; i < 16; i++) {
        hex += i < chunk.length ? chunk[i].toString(16).padStart(2, "0") + " " : "   ";
        if (i === 7) hex += " ";
        const c = i < chunk.length ? chunk[i] : 0;
        ascii += c >= 0x20 && c < 0x7f ? String.fromCharCode(c) : ".";
      }
      rows.push({ off: o.toString(16).padStart(8, "0"), hex, ascii });
    }
    return rows;
  }, [bytes]);

  return (
    <div className="pv">
      <div className="pv-head">
        <div className="pv-name">
          {n.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
          <span title={n.path}>{n.name}</span>
        </div>
        <div className="pv-path mono">{n.path}</div>
      </div>
      <div className="pv-meta">
        <div>
          <label>Ukuran</label>
          <span>{fmtSize(n.size)}</span>
        </div>
        <div>
          <label>Mode</label>
          <span className="mono">{modeString(n.kind, n.mode)}</span>
        </div>
        <div>
          <label>Owner</label>
          <span className="mono">
            {n.uid}:{n.gid}
          </span>
        </div>
        <div>
          <label>Diubah</label>
          <span className="mono">{fmtTime(n.mtime)}</span>
        </div>
        <div>
          <label>Inode</label>
          <span className="mono">{n.inode}</span>
        </div>
        <div>
          <label>Status</label>
          <span>{n.deleted ? "deleted" : "allocated"}</span>
        </div>
      </div>

      <div className="tags-row">
        <span className="muted small">Tag:</span>
        {tags.map((t) => (
          <span key={t.id} className="chip">
            {t.label}
            <button className="chip-x" onClick={() => onRemoveTag(t.id)} title="hapus tag">
              ×
            </button>
          </span>
        ))}
        <input
          className="tag-input"
          placeholder="+ tag (Enter)"
          value={tagInput}
          onChange={(e) => setTagInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && tagInput.trim()) {
              onAddTag(n.id, tagInput.trim());
              setTagInput("");
            }
          }}
        />
      </div>

      <div className="tabs">
        <button className={"tab " + (view === "text" ? "active" : "")} onClick={() => setView("text")}>
          Text
        </button>
        <button className={"tab " + (view === "hex" ? "active" : "")} onClick={() => setView("hex")}>
          Hex
        </button>
        {content && content.truncated && <span className="muted small">preview dipotong</span>}
      </div>

      <div className="pv-body">
        {!content && <div className="muted pad">Memuat…</div>}
        {content && view === "text" && <pre className="textview">{text}</pre>}
        {content && view === "hex" && (
          <div className="hexview">
            {hexRows.map((r) => (
              <div key={r.off} className="hexrow">
                <span className="hexoff">{r.off}</span>
                <span className="hexbytes">{r.hex}</span>
                <span className="hexascii">{r.ascii}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
