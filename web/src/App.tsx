import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, token, type CaseState, type Content, type GrepResult, type Node, type Source, type Tag, type TimelineEvent } from "./api";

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
  const [path, setPath] = useState("/");
  const [entries, setEntries] = useState<Node[]>([]);
  const [selected, setSelected] = useState<{ node: Node; volumeId: number } | null>(null);
  const [content, setContent] = useState<Content | null>(null);
  const [view, setView] = useState<"text" | "hex">("text");

  const [query, setQuery] = useState("");
  const [searchAll, setSearchAll] = useState(true);
  const [contentSearch, setContentSearch] = useState(false);
  const [searchRes, setSearchRes] = useState<Node[] | null>(null);

  const [panel, setPanel] = useState<"browse" | "timeline" | "tags">("browse");
  const [timeline, setTimeline] = useState<TimelineEvent[] | null>(null);
  const [tagsList, setTagsList] = useState<Tag[] | null>(null);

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
    setPath("/");
    setSelected(null);
    setContent(null);
    setQuery("");
    setSearchRes(null);
    setGrepMode(false);
    setGrepRes(null);
    setPanel("browse");
  }, [sourceId]);

  useEffect(() => {
    if (!volume) {
      setEntries([]);
      return;
    }
    let cancel = false;
    api<{ nodes: Node[] }>(`/api/dir?volume_id=${volume.id}&path=${encodeURIComponent(path)}`)
      .then((r) => {
        // $OrphanFiles adalah direktori virtual Sleuth Kit, bukan entri nyata.
        if (!cancel) setEntries(r.nodes.filter((n) => n.name !== "$OrphanFiles"));
      })
      .catch((e) => setErr(String(e)));
    return () => {
      cancel = true;
    };
  }, [volume?.id, path]);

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

  const navigate = useCallback((p: string) => {
    setPath(p);
    setSelected(null);
    setContent(null);
    setQuery("");
    setPanel("browse");
  }, []);

  const openEntry = useCallback(
    (n: Node, volumeId: number, sourceOfNode?: number) => {
      if (sourceOfNode && sourceOfNode !== sourceId) setSourceId(sourceOfNode);
      setPanel("browse");
      if (n.kind === KIND_DIR) {
        navigate(n.path);
      } else {
        setPath(parentOf(n.path));
        void selectFile(n, volumeId);
      }
    },
    [navigate, selectFile, sourceId]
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
      const r = await api<{ source_id: number }>("/api/sources", {
        method: "POST",
        body: JSON.stringify({ path: p }),
      });
      setAddPath("");
      await refresh(r.source_id);
    } catch (e) {
      setErr(String(e));
    } finally {
      setAdding(false);
    }
  }, [addPath, refresh]);

  const crumbs = useMemo(() => {
    if (path === "/") return [{ label: "/", path: "/" }];
    const parts = path.split("/").filter(Boolean);
    const out = [{ label: "/", path: "/" }];
    let acc = "";
    for (const p of parts) {
      acc += "/" + p;
      out.push({ label: p, path: acc });
    }
    return out;
  }, [path]);

  const centerMode: "grep" | "search" | "browse" | "timeline" | "tags" = grepMode
    ? "grep"
    : query.trim()
      ? "search"
      : panel;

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
          className={"btn " + (grepMode ? "btn-active" : "")}
          onClick={() => setGrepMode((v) => !v)}
          title="Cari byte mentah di seluruh image"
        >
          Grep
        </button>
      </header>

      <div className="body">
        <aside className="sidebar">
          <div className="side-title">SOURCES</div>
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
                    {v && v.stats.deleted > 0 ? ` · ${v.stats.deleted} deleted` : ""}
                  </div>
                </button>
              );
            })}
            {(st?.sources ?? []).length === 0 && (
              <div className="muted small">Belum ada source.</div>
            )}
          </div>

          <div className="add-box">
            <div className="side-title">ADD DATA SOURCE</div>
            <input
              className="input"
              placeholder="/path/ke/image.img | .vdi | .vmdk"
              value={addPath}
              onChange={(e) => setAddPath(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void addSource();
              }}
              disabled={adding}
            />
            <button className="btn btn-primary wide" onClick={() => void addSource()} disabled={adding}>
              {adding ? "Mengindeks…" : "Tambah & index"}
            </button>
          </div>

          <div className="side-foot">
            <div className="muted small">forlite M2 · lokal 127.0.0.1</div>
          </div>
        </aside>

        <main className="center">
          <div className="pathbar">
            {crumbs.map((c, i) => (
              <span key={c.path}>
                {i > 0 && <span className="sep">/</span>}
                <button
                  className="crumb"
                  onClick={() => {
                    setGrepMode(false);
                    navigate(c.path);
                  }}
                >
                  {c.label}
                </button>
              </span>
            ))}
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
          ) : centerMode === "search" ? (
            <SearchView results={searchRes} onOpen={(n) => openEntry(n, n.volume_id ?? volume?.id ?? 0, n.source_id)} />
          ) : !volume ? (
            <div className="empty">
              <h2>Belum ada evidence</h2>
              <p>Tambahkan path image / folder di panel kiri. Langsung diindeks, tanpa langkah host.</p>
            </div>
          ) : (
            <div className="tablewrap">
              <table className="tbl">
                <thead>
                  <tr>
                    <th>Nama</th>
                    <th className="num">Ukuran</th>
                    <th>Mode</th>
                    <th>Uid:Gid</th>
                    <th>Diubah</th>
                  </tr>
                </thead>
                <tbody>
                  {path !== "/" && (
                    <tr className="row" onClick={() => navigate(parentOf(path))}>
                      <td>
                        <FolderIcon /> ..
                      </td>
                      <td className="num">—</td>
                      <td></td>
                      <td></td>
                      <td></td>
                    </tr>
                  )}
                  {entries.map((n) => (
                    <tr
                      key={n.id}
                      className={
                        "row" +
                        (selected?.node.id === n.id ? " selected" : "") +
                        (n.deleted ? " deleted" : "")
                      }
                      onClick={() => openEntry(n, volume.id)}
                    >
                      <td className="name">
                        {n.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
                        <span>{n.name}</span>
                        {n.deleted && <span className="tag-del">deleted</span>}
                      </td>
                      <td className="num">{n.kind === KIND_DIR ? "—" : fmtSize(n.size)}</td>
                      <td className="mono">{modeString(n.kind, n.mode)}</td>
                      <td className="mono">
                        {n.uid}:{n.gid}
                      </td>
                      <td className="mono">{fmtTime(n.mtime)}</td>
                    </tr>
                  ))}
                  {entries.length === 0 && (
                    <tr>
                      <td colSpan={5} className="muted pad">
                        (direktori kosong)
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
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
              <td className="name">
                <div className="name-line">
                  {n.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
                  <span>{n.path}</span>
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
      <table className="tbl">
        <thead>
          <tr>
            <th>Waktu</th>
            <th>Nama</th>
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
              <td className="mono nowrap">{fmtTime(ev.mtime)}</td>
              <td className="name">
                <div className="name-line">
                  {ev.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
                  <span>{ev.path}</span>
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
              <td className="name">
                <div className="name-line">
                  <FileIcon />
                  <span>{t.path}</span>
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
