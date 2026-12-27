import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  rawUrl,
  type ArchiveEntryPreview,
  type ArchiveList,
  type Content,
  type DocumentView,
  type FileInfo,
  type HashInfo,
  type MetadataReport,
  type Node,
  type Note,
  type ParsedEmail,
  type StringsResult,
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
  modeString,
  type OpenMenu,
  u,
} from "./util";
import { Dropdown } from "./Dropdown";
import { VirtualTable } from "./virtual";

type Tab = "text" | "hex" | "metadata" | "strings" | "image" | "archive" | "document" | "email";

// Alt + letter switches preview tabs, so Ctrl+Z/X/C/V stay free for editing and
// copy and Ctrl+B keeps toggling the sidebar.
const TAB_SHORTCUT: Record<Tab, { key: string; hint: string }> = {
  text: { key: "KeyZ", hint: "Alt+Z" },
  hex: { key: "KeyX", hint: "Alt+X" },
  metadata: { key: "KeyC", hint: "Alt+C" },
  strings: { key: "KeyV", hint: "Alt+V" },
  image: { key: "KeyB", hint: "Alt+B" },
  archive: { key: "KeyN", hint: "Alt+N" },
  document: { key: "KeyM", hint: "Alt+M" },
  email: { key: "Comma", hint: "Alt+," },
};

const META_MIN = u(72);
const META_BODY_MIN = u(140);
const META_KEY = "forlite.metaHeight";
const TEXT_CHUNK = 64 * 1024;

/** Render text previews in bounded chunks so huge files stay responsive. */
function TextViewer({ text }: { text: string }) {
  const [limit, setLimit] = useState(TEXT_CHUNK);
  const shown = text.length > limit ? text.slice(0, limit) : text;
  return (
    <>
      <pre className="textview">{shown}</pre>
      {shown.length < text.length && (
        <div className="pv-more">
          <span className="muted small">
            Showing {shown.length.toLocaleString()} of {text.length.toLocaleString()} characters
          </span>
          <button className="btn small" onClick={() => setLimit((v) => v + TEXT_CHUNK)}>
            Show more
          </button>
        </div>
      )}
    </>
  );
}

export type PreviewApi = {
  focusNotes: () => void;
  focusTags: () => void;
  computeHash: () => void;
};

export function Preview({
  sel,
  content,
  onAddTag,
  onRemoveTag,
  onClose,
  openMenu,
  onError,
  onNotesChanged,
  apiRef,
}: {
  sel: { node: Node; volumeId: number };
  content: Content | null;
  onAddTag: (nodeId: number, label: string) => void;
  onRemoveTag: (tagId: number) => void;
  onClose: () => void;
  openMenu: OpenMenu;
  onError: (msg: string) => void;
  onNotesChanged?: () => void;
  apiRef?: { current: PreviewApi | null };
}) {
  const n = content?.node ?? sel.node;
  const volumeId = sel.volumeId;
  const [tagInput, setTagInput] = useState("");
  const [tagOpen, setTagOpen] = useState(false);
  const tags = content?.tags ?? [];
  const tagInputRef = useRef<HTMLInputElement>(null);
  const noteInputRef = useRef<HTMLInputElement>(null);

  const [notes, setNotes] = useState<Note[]>([]);
  const [noteDraft, setNoteDraft] = useState("");
  const [noteBusy, setNoteBusy] = useState(false);
  const [emails, setEmails] = useState<ParsedEmail[] | null>(null);
  const [emailLoading, setEmailLoading] = useState(false);
  const [emailErr, setEmailErr] = useState<string | null>(null);
  const [expandedMail, setExpandedMail] = useState<number | null>(null);

  const [metaHeight, setMetaHeight] = useState<number | null>(() => {
    const raw = typeof localStorage !== "undefined" ? localStorage.getItem(META_KEY) : null;
    const n = Number(raw);
    return raw !== null && Number.isFinite(n) && n >= META_MIN ? n : null;
  });
  const rootRef = useRef<HTMLDivElement>(null);

  const [info, setInfo] = useState<FileInfo | null>(null);
  const [infoErr, setInfoErr] = useState<string | null>(null);
  const [userTab, setUserTab] = useState<Tab | null>(null);
  const [forceText, setForceText] = useState(false);

  const [hashBusy, setHashBusy] = useState(false);
  const [hashesHidden, setHashesHidden] = useState(false);
  const [computedHash, setComputedHash] = useState<HashInfo | null>(null);

  const [meta, setMeta] = useState<MetadataReport | null>(null);
  const [metaLoading, setMetaLoading] = useState(false);
  const [metaErr, setMetaErr] = useState<string | null>(null);

  const [strings, setStrings] = useState<StringsResult | null>(null);
  const [strLoading, setStrLoading] = useState(false);
  const [strErr, setStrErr] = useState<string | null>(null);
  const [strMin, setStrMin] = useState(4);
  const [strFilter, setStrFilter] = useState("");

  const [archive, setArchive] = useState<ArchiveList | null>(null);
  const [archLoading, setArchLoading] = useState(false);
  const [archErr, setArchErr] = useState<string | null>(null);
  const [archBusyIdx, setArchBusyIdx] = useState<number | null>(null);
  const [entryPrev, setEntryPrev] = useState<ArchiveEntryPreview | null>(null);
  const [entryErr, setEntryErr] = useState<string | null>(null);

  const [doc, setDoc] = useState<DocumentView | null>(null);
  const [docLoading, setDocLoading] = useState(false);
  const [docErr, setDocErr] = useState<string | null>(null);
  const [sheetIdx, setSheetIdx] = useState(0);

  const [fit, setFit] = useState(true);
  const [zoom, setZoom] = useState(100);
  const [imgDims, setImgDims] = useState<{ w: number; h: number } | null>(null);

  // File inspector info (type/MIME/timestamps/cached hash).
  useEffect(() => {
    let cancel = false;
    setInfo(null);
    setInfoErr(null);
    const params = new URLSearchParams({ volume_id: String(volumeId), path: n.path });
    api<FileInfo>(`/api/fileinfo?${params.toString()}`)
      .then((r) => {
        if (cancel) return;
        setInfo(r);
        setNotes(r.notes ?? []);
      })
      .catch((e) => {
        if (!cancel) setInfoErr(String(e).replace(/^Error:\s*/, ""));
      });
    return () => {
      cancel = true;
    };
  }, [volumeId, n.path]);

  // Default tab is derived from the preview kind before the first paint, so
  // binary data never gets laid out as text while an effect is pending.
  const tab: Tab = userTab ?? (content?.preview === "hex" ? "hex" : "text");

  // Metadata tab load (lazy).
  useEffect(() => {
    if (tab !== "metadata" || meta || metaLoading) return;
    setMetaLoading(true);
    setMetaErr(null);
    const params = new URLSearchParams({ volume_id: String(volumeId), path: n.path });
    api<MetadataReport>(`/api/metadata?${params.toString()}`)
      .then((r) => setMeta(r))
      .catch((e) => setMetaErr(String(e).replace(/^Error:\s*/, "")))
      .finally(() => setMetaLoading(false));
  }, [tab, meta, metaLoading, volumeId, n.path]);

  // Strings tab load (lazy, re-run on min length).
  useEffect(() => {
    if (tab !== "strings") return;
    let cancel = false;
    setStrLoading(true);
    setStrErr(null);
    const params = new URLSearchParams({
      volume_id: String(volumeId),
      path: n.path,
      min: String(strMin),
      limit: "3000",
    });
    api<StringsResult>(`/api/strings?${params.toString()}`)
      .then((r) => {
        if (!cancel) setStrings(r);
      })
      .catch((e) => {
        if (!cancel) setStrErr(String(e).replace(/^Error:\s*/, ""));
      })
      .finally(() => {
        if (!cancel) setStrLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [tab, strMin, volumeId, n.path]);

  // Archive tab load (lazy).
  useEffect(() => {
    if (tab !== "archive" || archive || archLoading) return;
    setArchLoading(true);
    setArchErr(null);
    const params = new URLSearchParams({ volume_id: String(volumeId), path: n.path });
    api<ArchiveList>(`/api/archive?${params.toString()}`)
      .then((r) => setArchive(r))
      .catch((e) => setArchErr(String(e).replace(/^Error:\s*/, "")))
      .finally(() => setArchLoading(false));
  }, [tab, archive, archLoading, volumeId, n.path]);

  // Document tab load (lazy); PDF is embedded by the browser viewer instead.
  useEffect(() => {
    if (tab !== "document" || doc || docLoading) return;
    if (info?.mime === "application/pdf") return;
    setDocLoading(true);
    setDocErr(null);
    const params = new URLSearchParams({ volume_id: String(volumeId), path: n.path });
    api<DocumentView>(`/api/document?${params.toString()}`)
      .then((r) => setDoc(r))
      .catch((e) => setDocErr(String(e).replace(/^Error:\s*/, "")))
      .finally(() => setDocLoading(false));
  }, [tab, doc, docLoading, info?.mime, volumeId, n.path]);

  // Email contextual tab (M9): parse EML/MBOX messages of this node.
  const isEmailCandidate = /\.(eml|mbox|mbx|olm)$/i.test(n.name) || ["inbox", "sent", "drafts", "outbox", "mbox"].includes(n.name.toLowerCase());
  useEffect(() => {
    if (tab !== "email" || emails || emailLoading) return;
    let cancel = false;
    setEmailLoading(true);
    setEmailErr(null);
    const params = new URLSearchParams({ volume_id: String(volumeId), path: n.path });
    api<{ messages: ParsedEmail[] }>(`/api/artifacts/email/messages?${params.toString()}`)
      .then((r) => {
        if (!cancel) setEmails(r.messages);
      })
      .catch((e) => {
        if (!cancel) setEmailErr(String(e).replace(/^Error:\s*/, ""));
      })
      .finally(() => {
        if (!cancel) setEmailLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [tab, emails, emailLoading, volumeId, n.path]);

  const saveNote = async () => {
    const body = noteDraft.trim();
    if (!body) return;
    setNoteBusy(true);
    try {
      const created = await api<Note>("/api/notes", {
        method: "POST",
        body: JSON.stringify({ node_id: n.id, body }),
      });
      setNotes((prev) => [...prev, created]);
      setNoteDraft("");
      onNotesChanged?.();
    } catch (e) {
      onError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setNoteBusy(false);
    }
  };

  const deleteNote = async (id: number) => {
    try {
      await api(`/api/notes/${id}`, { method: "DELETE" });
      setNotes((prev) => prev.filter((x) => x.id !== id));
      onNotesChanged?.();
    } catch (e) {
      onError(String(e).replace(/^Error:\s*/, ""));
    }
  };

  // Horizontal splitter meta <-> tabs+body (M8).
  const clampMeta = (h: number) => {
    const total = rootRef.current?.clientHeight ?? 600;
    const max = Math.max(META_MIN, total - META_BODY_MIN);
    return Math.min(Math.max(h, META_MIN), max);
  };
  const startMetaDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const startY = e.clientY;
    const startH = metaHeight ?? e.currentTarget.previousElementSibling?.clientHeight ?? 160;
    const move = (ev: PointerEvent) => {
      setMetaHeight(clampMeta(startH + (ev.clientY - startY)));
    };
    const up = () => {
      document.body.classList.remove("resizing-row");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
    };
    document.body.classList.add("resizing-row");
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };
  useEffect(() => {
    try {
      if (metaHeight === null) localStorage.removeItem(META_KEY);
      else localStorage.setItem(META_KEY, String(Math.round(metaHeight)));
    } catch {
      /* ignore */
    }
  }, [metaHeight]);

  const computeHash = useCallback(async () => {
    setHashBusy(true);
    try {
      const params = new URLSearchParams({ volume_id: String(volumeId), path: n.path });
      const h = await api<{ sha256: string; sha1: string; md5: string; size: number; computed_at: number; cached: boolean }>(
        `/api/hash?${params.toString()}`
      );
      setComputedHash({
        sha256: h.sha256,
        sha1: h.sha1,
        md5: h.md5,
        size: h.size,
        computed_at: h.computed_at,
      });
      setHashesHidden(false);
    } catch (e) {
      onError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setHashBusy(false);
    }
  }, [volumeId, n.path, onError]);

  const hash = computedHash ?? info?.hash ?? null;

  // Focus the tag input after it mounts when opened from a shortcut/header.
  useEffect(() => {
    if (tagOpen) tagInputRef.current?.focus();
  }, [tagOpen]);

  // Expose actions used by global Ctrl+N / Ctrl+T / Ctrl+H shortcuts.
  useEffect(() => {
    if (!apiRef) return;
    apiRef.current = {
      focusNotes: () => noteInputRef.current?.focus(),
      focusTags: () => {
        setTagOpen(true);
        tagInputRef.current?.focus();
      },
      computeHash: () => {
        void computeHash();
      },
    };
    return () => {
      if (apiRef) apiRef.current = null;
    };
  }, [apiRef, computeHash]);

  const openArchiveEntry = async (idx: number) => {
    setArchBusyIdx(idx);
    setEntryErr(null);
    try {
      const params = new URLSearchParams({
        volume_id: String(volumeId),
        path: n.path,
        index: String(idx),
      });
      const r = await api<ArchiveEntryPreview>(`/api/archive/entry?${params.toString()}`);
      setEntryPrev(r);
    } catch (e) {
      setEntryPrev(null);
      setEntryErr(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setArchBusyIdx(null);
    }
  };

  const bytes = useMemo(() => (content ? b64ToBytes(content.data_base64) : null), [content]);
  const isTextPreview = content?.preview === "text";
  const text = useMemo(() => {
    if (!bytes || (!isTextPreview && !forceText)) return "";
    const decoded = new TextDecoder("utf-8", { fatal: false }).decode(bytes);
    // C0 controls (except whitespace) render as tofu boxes and are extremely
    // slow in WebKitGTK; make them visible without stressing shaping.
    return decoded.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]/g, "·");
  }, [bytes, isTextPreview, forceText]);

  const filteredStrings = useMemo(() => {
    if (!strings) return [];
    const q = strFilter.trim().toLowerCase();
    if (!q) return strings.strings;
    return strings.strings.filter(
      (s) => s.text.toLowerCase().includes(q) || s.offset.toString(16).includes(q)
    );
  }, [strings, strFilter]);

  const copyText = async (s: string) => {
    try {
      await navigator.clipboard.writeText(s);
    } catch {
      onError("Clipboard is not available");
    }
  };

  const viewer = info?.viewer ?? null;
  const isDir = n.kind === KIND_DIR;

  // Preview tab shortcuts (capture phase so contextual tabs can take priority
  // over global Ctrl+B when an Image tab is present).
  useEffect(() => {
    // Alt + letter avoids the Ctrl/Z/X/C/V editing and copy shortcuts.
    const keys: Record<string, Tab> = {
      KeyZ: "text",
      KeyX: "hex",
      KeyC: "metadata",
      KeyV: "strings",
    };
    if (viewer === "image") keys.KeyB = "image";
    if (viewer === "archive") keys.KeyN = "archive";
    if (viewer === "document") keys.KeyM = "document";
    if (isEmailCandidate) keys.Comma = "email";
    const onKey = (e: KeyboardEvent) => {
      if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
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
      if (document.querySelector(".modal-backdrop, .ctx-menu")) return;
      const target = keys[e.code];
      if (!target) return;
      e.preventDefault();
      e.stopPropagation();
      setUserTab(target);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [viewer, isEmailCandidate]);

  const tabs: { id: Tab; label: string }[] = [
    { id: "text", label: "Text" },
    { id: "hex", label: "Hex" },
    { id: "metadata", label: "Metadata" },
    { id: "strings", label: "Strings" },
  ];
  if (viewer === "image") tabs.push({ id: "image", label: "Image" });
  if (viewer === "archive") tabs.push({ id: "archive", label: "Archive" });
  if (viewer === "document") tabs.push({ id: "document", label: "Document" });
  if (isEmailCandidate) tabs.push({ id: "email", label: "Email" });

  const metaData = useMemo(() => {
    const node = info?.node ?? n;
    return node;
  }, [info, n]);

  return (
    <div className="pv" ref={rootRef}>
      <div className="pv-head">
        <div className="pv-title">
          <div className="pv-name">
            {n.kind === KIND_DIR ? <FolderIcon /> : <FileIcon />}
            <span title={n.path}>{n.name}</span>
          </div>
          <div className="pv-path mono" title={n.path}>
            {n.path}
          </div>
        </div>
        <div className="pv-head-tags">
          {info?.mismatch && <span className="pv-badge warn" title={info.mismatch}>mismatch</span>}
          {info?.encrypted && <span className="pv-badge warn" title={info.encrypted}>encrypted</span>}
          {notes.length > 0 && <span className="pv-badge" title={`${notes.length} analyst note(s)`}>{notes.length} note{notes.length === 1 ? "" : "s"}</span>}
          {tags.slice(0, 3).map((t) => (
            <span key={t.id} className="chip">
              {t.label}
              <button
                className="chip-x"
                onClick={() => onRemoveTag(t.id)}
                title="remove tag"
                aria-label={`remove tag ${t.label}`}
              >
                ×
              </button>
            </span>
          ))}
          {tags.length > 3 && <span className="chip more" title={tags.slice(3).map((t) => t.label).join(", ")}>+{tags.length - 3}</span>}
          {tagOpen ? (
            <input
              ref={tagInputRef}
              className="tag-input"
              placeholder="tag (Enter)"
              aria-label="Add tag"
              autoFocus
              value={tagInput}
              onChange={(e) => setTagInput(e.target.value)}
              onBlur={() => {
                if (!tagInput.trim()) setTagOpen(false);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && tagInput.trim()) {
                  onAddTag(n.id, tagInput.trim());
                  setTagInput("");
                  setTagOpen(false);
                } else if (e.key === "Escape") {
                  // Cancel editing only: keep the half-written draft intact.
                  e.preventDefault();
                  e.stopPropagation();
                  e.currentTarget.blur();
                }
              }}
            />
          ) : (
            <button className="tag-add" onClick={() => setTagOpen(true)} title="Add a tag" aria-label="Add tag">
              + tag
            </button>
          )}
        </div>
        <button className="icon-btn pv-close" onClick={onClose} aria-label="Close preview" title="Close preview">
          ×
        </button>
      </div>

      <div
        className="pv-meta grouped"
        style={metaHeight !== null ? { height: metaHeight, maxHeight: "none", flex: "none" } : undefined}
        data-scope="fileinfo"
        onContextMenu={(e) =>
          openMenu(e, {
            copyText: [
              `Type: ${info?.file_type ?? ""}`,
              `MIME: ${info?.mime ?? ""}`,
              `Size: ${fmtSize(metaData.size)}`,
              `Mode: ${modeString(metaData.kind, metaData.mode)}`,
              `Status: ${metaData.deleted ? "deleted" : "allocated"}`,
              `Inode: ${metaData.inode}`,
              `Owner: ${metaData.uid}:${metaData.gid}`,
              `Created: ${fmtTime(metaData.crtime)}`,
              `Accessed: ${fmtTime(metaData.atime)}`,
              `Modified: ${fmtTime(metaData.mtime)}`,
              `Changed: ${fmtTime(metaData.ctime)}`,
              `Mismatch: ${info?.mismatch ?? "-"}`,
              `Encrypted: ${info?.encrypted ?? "-"}`,
            ].join("\n"),
          })
        }
      >
        {infoErr && <div className="pv-info-err">{infoErr}</div>}
        <div className="pv-group">
          <div className="pv-group-title">Identity / type</div>
          <div className="pv-grid three">
            <div>
              <label>Type</label>
              <span title={info?.file_type ?? ""}>{info?.file_type ?? "…"}</span>
            </div>
            <div>
              <label>MIME</label>
              <span className="mono" title={info?.mime ?? ""}>{info?.mime ?? "…"}</span>
            </div>
            <div>
              <label>Size</label>
              <span className="mono">{fmtSize(metaData.size)}</span>
            </div>
            <div>
              <label>Mode</label>
              <span className="mono">{modeString(metaData.kind, metaData.mode)}</span>
            </div>
            <div>
              <label>Status</label>
              <span>{metaData.deleted ? "deleted" : "allocated"}</span>
            </div>
            <div>
              <label>Inode</label>
              <span className="mono">{metaData.inode}</span>
            </div>
            <div className="span-all">
              <label>Owner</label>
              <span className="mono">
                {metaData.uid}:{metaData.gid}
              </span>
            </div>
            {info?.mismatch && (
              <div className="span-all">
                <label>Extension check</label>
                <span className="warn-text" title={info.mismatch}>{info.mismatch}</span>
              </div>
            )}
            {info?.encrypted && (
              <div className="span-all">
                <label>Encryption</label>
                <span className="warn-text" title={info.encrypted}>{info.encrypted}</span>
              </div>
            )}
          </div>
        </div>
        <div className="pv-group">
          <div className="pv-group-title">Time</div>
          <div className="pv-grid two">
            <div>
              <label>Created</label>
              <span className="mono" title={fmtTimeFull(metaData.crtime)}>{fmtTime(metaData.crtime)}</span>
            </div>
            <div>
              <label>Accessed</label>
              <span className="mono" title={fmtTimeFull(metaData.atime)}>{fmtTime(metaData.atime)}</span>
            </div>
            <div>
              <label>Modified</label>
              <span className="mono" title={fmtTimeFull(metaData.mtime)}>{fmtTime(metaData.mtime)}</span>
            </div>
            <div>
              <label>Changed</label>
              <span className="mono" title={fmtTimeFull(metaData.ctime)}>{fmtTime(metaData.ctime)}</span>
            </div>
          </div>
        </div>
        <div className="pv-group">
          <div className="pv-group-title pv-hash-title">
            <span>Hash</span>
            {hash && (
              <button
                className="icon-btn pv-eye-btn"
                onClick={() => setHashesHidden((v) => !v)}
                aria-label={hashesHidden ? "Show hashes" : "Hide hashes"}
                aria-pressed={hashesHidden}
                title={hashesHidden ? "Show hashes" : "Hide hashes"}
              >
                {hashesHidden ? (
                  <svg style={{ width: "0.8125rem", height: "0.8125rem" }} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94" />
                    <path d="M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19" />
                    <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
                    <path d="M1 1l22 22" />
                  </svg>
                ) : (
                  <svg style={{ width: "0.8125rem", height: "0.8125rem" }} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8S1 12 1 12z" />
                    <circle cx="12" cy="12" r="3" />
                  </svg>
                )}
              </button>
            )}
          </div>
          {hash ? (
            hashesHidden ? (
              <span className="muted small">Hashes hidden.</span>
            ) : (
              <div className="pv-hash-list">
                <div className="pv-hash-row">
                  <label>SHA-256</label>
                  <span className="mono hash-val" title={hash.sha256}>{hash.sha256}</span>
                  <button className="btn small" onClick={() => void copyText(hash.sha256)} title="Copy SHA-256">
                    Copy
                  </button>
                </div>
                <div className="pv-hash-row">
                  <label>SHA-1</label>
                  <span className="mono hash-val" title={hash.sha1}>{hash.sha1}</span>
                  <button className="btn small" onClick={() => void copyText(hash.sha1)} title="Copy SHA-1">
                    Copy
                  </button>
                </div>
                <div className="pv-hash-row">
                  <label>MD5</label>
                  <span className="mono hash-val" title={hash.md5}>{hash.md5}</span>
                  <button className="btn small" onClick={() => void copyText(hash.md5)} title="Copy MD5">
                    Copy
                  </button>
                </div>
              </div>
            )
          ) : (
            <div className="pv-hash-row">
              <span className="muted small">
                {isDir ? "Hashes are not available for directories." : "Hashes are computed on demand (not at indexing)."}
              </span>
              {!isDir && (
                <button className="btn small" onClick={() => void computeHash()} disabled={hashBusy}>
                  {hashBusy ? "Computing…" : "Compute hash"}
                </button>
              )}
            </div>
          )}
        </div>
        <div className="pv-group">
          <div className="pv-group-title">Notes</div>
          {notes.length > 0 && (
            <div className="pv-notes">
              {notes.map((nt) => (
                <div key={nt.id} className="pv-note">
                  <span>{nt.body}</span>
                  <button className="chip-x" onClick={() => void deleteNote(nt.id)} title="Delete note" aria-label="Delete note">×</button>
                </div>
              ))}
            </div>
          )}
          <div className="pv-note-add">
            <input
              ref={noteInputRef}
              className="input"
              placeholder="Add an analyst note…"
              value={noteDraft}
              onChange={(e) => setNoteDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void saveNote();
                else if (e.key === "Escape") {
                  // Cancel editing only: keep the half-written draft intact.
                  e.preventDefault();
                  e.stopPropagation();
                  e.currentTarget.blur();
                }
              }}
              disabled={noteBusy}
            />
            <button className="btn small" onClick={() => void saveNote()} disabled={noteBusy || !noteDraft.trim()}>
              {noteBusy ? "Saving…" : "Add note"}
            </button>
          </div>
        </div>
      </div>

      <div
        className="pv-meta-splitter"
        role="separator"
        aria-orientation="horizontal"
        aria-label="Resize metadata pane"
        tabIndex={0}
        title="Drag to resize metadata · double-click to reset · arrow keys to adjust"
        onPointerDown={startMetaDrag}
        onDoubleClick={() => setMetaHeight(null)}
        onKeyDown={(e) => {
          if (e.key === "ArrowUp") {
            e.preventDefault();
            const cur = metaHeight ?? 160;
            setMetaHeight(clampMeta(cur - (e.shiftKey ? 64 : 16)));
          } else if (e.key === "ArrowDown") {
            e.preventDefault();
            const cur = metaHeight ?? 160;
            setMetaHeight(clampMeta(cur + (e.shiftKey ? 64 : 16)));
          }
        }}
      />

      <div className="pv-main">
      <div className="tabs" role="tablist" aria-label="Preview tabs">
        {tabs.map((t) => (
          <button
            key={t.id}
            role="tab"
            aria-selected={tab === t.id}
            className={"tab " + (tab === t.id ? "active" : "")}
            title={`${t.label} (${TAB_SHORTCUT[t.id].hint})`}
            onClick={() => setUserTab(t.id)}
          >
            {t.label}
          </button>
        ))}
        {content && content.truncated && tab !== "strings" && tab !== "metadata" && (
          <span className="muted small">preview truncated</span>
        )}
      </div>

      <div className="pv-body">
        {tab === "text" && (
          <div className="pv-scope" data-scope="text" onContextMenu={(e) => openMenu(e)}>
            {!content && <div className="muted pad">Loading…</div>}
            {content && !isTextPreview && !forceText && (
              <div className="muted pad binary-notice">
                <button
                  className="btn small"
                  onClick={() => setForceText(true)}
                  title="Render the raw bytes as text"
                >
                  Force Open
                </button>
              </div>
            )}
            {content && (isTextPreview || forceText) && <TextViewer text={text} />}
          </div>
        )}

        {tab === "hex" && (
          <div className="pv-scope" data-scope="hex" onContextMenu={(e) => openMenu(e)}>
            {!content && <div className="muted pad">Loading…</div>}
            {content && bytes && <HexDump bytes={bytes} />}
          </div>
        )}

        {tab === "metadata" && (
          <div className="pv-scope" data-scope="metadata" onContextMenu={(e) => openMenu(e)}>
            {metaLoading && <div className="muted pad">Reading metadata…</div>}
            {metaErr && <div className="muted pad">{metaErr}</div>}
            {meta && (
              <div className="meta-view">
                <div className="meta-head">
                  <span className="muted small">
                    Source: {meta.source} · {meta.entries.length} fields
                  </span>
                  <button
                    className="btn small"
                    onClick={() => void copyText(JSON.stringify(meta, null, 2))}
                    title="Copy metadata JSON"
                  >
                    Copy JSON
                  </button>
                </div>
                {meta.entries.length === 0 ? (
                  <div className="muted pad">No metadata fields were found for this file.</div>
                ) : (
                  <table className="kv-table">
                    <tbody>
                      {meta.entries.map((en, i) => (
                        <tr key={`${en.key}-${i}`}>
                          <th>{en.key}</th>
                          <td className="mono">{en.value}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </div>
            )}
          </div>
        )}

        {tab === "strings" && (
          <div
            className="pv-scope strings-view"
            data-scope="strings"
            onContextMenu={(e) => openMenu(e)}
          >
            <div className="viewer-toolbar">
              <label className="chk">
                Min length
                <Dropdown
                  className="mini-dropdown"
                  ariaLabel="Minimum string length"
                  value={String(strMin)}
                  options={[
                    { value: "4", label: "4" },
                    { value: "6", label: "6" },
                    { value: "8", label: "8" },
                  ]}
                  onChange={(v) => setStrMin(Number(v))}
                />
              </label>
              <input
                className="input"
                placeholder="Filter strings…"
                value={strFilter}
                onChange={(e) => setStrFilter(e.target.value)}
              />
              {strings && (
                <span className="muted small">
                  {filteredStrings.length} of {strings.strings.length} strings
                  {strings.truncated ? " · truncated" : ""}
                </span>
              )}
            </div>
            {strLoading && <div className="muted pad">Extracting strings…</div>}
            {strErr && <div className="muted pad">{strErr}</div>}
            {strings && !strLoading && (
              <VirtualTable
                count={filteredStrings.length}
                rowHeight={29}
                colSpan={3}
                className="strings-tbl"
                deps={filteredStrings}
                colgroup={
                  <colgroup>
                    <col className="col-off" />
                    <col className="col-enc" />
                    <col />
                  </colgroup>
                }
                head={
                  <tr>
                    <th>Offset</th>
                    <th>Encoding</th>
                    <th>String</th>
                  </tr>
                }
                renderRow={(i) => {
                  const s = filteredStrings[i];
                  return (
                    <tr key={`${s.offset}-${s.encoding}-${i}`} className="row srow">
                      <td className="mono">0x{s.offset.toString(16)}</td>
                      <td className="mono">{s.encoding}</td>
                      <td className="mono str-text" title={s.text}>{s.text}</td>
                    </tr>
                  );
                }}
              />
            )}
          </div>
        )}

        {tab === "image" && (
          <div className="pv-scope image-view" data-scope="image" onContextMenu={(e) => openMenu(e)}>
            <div className="viewer-toolbar">
              <button className="btn small" onClick={() => setFit(true)} disabled={fit}>
                Fit
              </button>
              <button
                className="btn small"
                onClick={() => {
                  setFit(false);
                  setZoom(100);
                }}
                disabled={!fit && zoom === 100}
              >
                100%
              </button>
              <button
                className="btn small"
                onClick={() => {
                  setFit(false);
                  setZoom((z) => Math.max(10, z - 25));
                }}
              >
                −
              </button>
              <button
                className="btn small"
                onClick={() => {
                  setFit(false);
                  setZoom((z) => Math.min(800, z + 25));
                }}
              >
                +
              </button>
              <span className="muted small">
                {imgDims ? `${imgDims.w} × ${imgDims.h} px` : "…"} · {info?.file_type}
                {!fit ? ` · ${zoom}%` : ""}
              </span>
            </div>
            <div className="image-stage">
              <img
                className="image-preview"
                src={rawUrl(volumeId, n.path)}
                alt={n.name}
                style={fit ? { maxWidth: "100%", maxHeight: "100%" } : { width: `${zoom}%`, maxWidth: "none" }}
                onLoad={(e) => {
                  const el = e.currentTarget;
                  setImgDims({ w: el.naturalWidth, h: el.naturalHeight });
                }}
                onError={() => onError("Image preview failed to load (format not supported by the browser?)")}
              />
            </div>
          </div>
        )}

        {tab === "archive" && (
          <div className="pv-scope archive-view" data-scope="archive" onContextMenu={(e) => openMenu(e)}>
            {archLoading && <div className="muted pad">Reading archive…</div>}
            {archErr && <div className="muted pad">{archErr}</div>}
            {archive && (
              <>
                <div className="viewer-toolbar">
                  <span className="muted small">
                    {archive.format} · {archive.entry_count} entries
                  </span>
                </div>
                <div className="arch-list">
                  <table className="tbl arch-tbl">
                    <colgroup>
                      <col />
                      <col className="col-size" />
                      <col className="col-size" />
                      <col className="col-time" />
                    </colgroup>
                    <thead>
                      <tr>
                        <th>Name</th>
                        <th className="num">Size</th>
                        <th className="num">Compressed</th>
                        <th>Modified</th>
                      </tr>
                    </thead>
                    <tbody>
                      {archive.entries.map((e, i) => (
                        <tr
                          key={`${e.name}-${i}`}
                          className={"row arch-row" + (entryPrev?.name === e.name ? " selected" : "")}
                          tabIndex={0}
                          onClick={() => {
                            if (!e.is_dir) void openArchiveEntry(i);
                          }}
                        >
                          <td className="namecell">
                            <div className="name-line">
                              {e.is_dir ? <FolderIcon /> : <FileIcon />}
                              <span className="path-text" title={e.name}>
                                {e.name}
                              </span>
                              {archBusyIdx === i && <span className="muted small">loading…</span>}
                            </div>
                          </td>
                          <td className="num">{e.is_dir ? "—" : fmtSize(e.size)}</td>
                          <td className="num">{e.is_dir ? "—" : fmtSize(e.compressed)}</td>
                          <td className="mono">{fmtTime(e.mtime)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
                {entryErr && <div className="muted pad">{entryErr}</div>}
                {entryPrev && (
                  <div className="arch-entry">
                    <div className="arch-entry-head">
                      <span className="mono" title={entryPrev.name}>{entryPrev.name}</span>
                      <span className="muted small">
                        {entryPrev.file_type} · {fmtSize(entryPrev.size)}
                        {entryPrev.truncated ? " · preview truncated" : ""}
                      </span>
                      <div className="spacer" />
                      <button className="btn small" onClick={() => setEntryPrev(null)}>
                        Close entry
                      </button>
                    </div>
                    <div className="arch-entry-body">
                      {entryPrev.mode === "text" && <pre className="textview">{entryPrev.text ?? ""}</pre>}
                      {entryPrev.mode === "image" && (
                        <img
                          className="image-preview"
                          alt={entryPrev.name}
                          src={`data:${entryPrev.mime};base64,${entryPrev.data_base64}`}
                        />
                      )}
                      {entryPrev.mode === "binary" && <HexDump bytes={b64ToBytes(entryPrev.data_base64)} />}
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        )}

        {tab === "document" && (
          <div className="pv-scope doc-view" data-scope="document" onContextMenu={(e) => openMenu(e)}>
            {info?.mime === "application/pdf" ? (
              <iframe
                className="doc-pdf"
                title="PDF preview"
                src={rawUrl(volumeId, n.path)}
              />
            ) : (
              <>
                {docLoading && <div className="muted pad">Parsing document…</div>}
                {docErr && <div className="muted pad">{docErr}</div>}
                {doc?.kind === "docx" && (
                  <div className="docx-view">
                    <div className="viewer-toolbar">
                      <span className="muted small">
                        {doc.paragraphs.length} paragraphs · {doc.tables} tables · {doc.images.length} images
                        {doc.truncated ? " · truncated" : ""}
                      </span>
                    </div>
                    <div className="docx-body">
                      {doc.paragraphs.length === 0 && <div className="muted pad">(no text)</div>}
                      {doc.paragraphs.map((p, i) => (
                        <p key={i}>{p}</p>
                      ))}
                    </div>
                    {doc.images.length > 0 && (
                      <div className="docx-images muted small">
                        Embedded media: {doc.images.join(", ")}
                      </div>
                    )}
                  </div>
                )}
                {doc?.kind === "xlsx" && (
                  <div className="xlsx-view">
                    <div className="sheet-tabs">
                      {doc.sheets.map((s, i) => (
                        <button
                          key={s.name + i}
                          className={"tab " + (sheetIdx === i ? "active" : "")}
                          onClick={() => setSheetIdx(i)}
                        >
                          {s.name}
                        </button>
                      ))}
                    </div>
                    {doc.sheets[sheetIdx] && (
                      <div className="sheet-body">
                        <div className="muted small pad">
                          {doc.sheets[sheetIdx].rows.length} rows
                          {doc.sheets[sheetIdx].truncated ? " · truncated" : ""}
                        </div>
                        <table className="tbl xlsx-tbl">
                          <tbody>
                            {doc.sheets[sheetIdx].rows.map((r, ri) => (
                              <tr key={ri}>
                                <th className="rowno">{ri + 1}</th>
                                {r.map((c, ci) => (
                                  <td key={ci} className="mono">{c}</td>
                                ))}
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                    )}
                  </div>
                )}
                {doc?.kind === "pptx" && (
                  <div className="pptx-view">
                    {doc.slides.map((s) => (
                      <div key={s.index} className="slide-card">
                        <div className="slide-title">Slide {s.index}</div>
                        <pre className="textview">{s.text || "(no text)"}</pre>
                      </div>
                    ))}
                  </div>
                )}
                {doc?.kind === "unsupported" && <div className="muted pad">{doc.message}</div>}
              </>
            )}
          </div>
        )}

        {tab === "email" && (
          <div className="pv-scope email-view" data-scope="email" onContextMenu={(e) => openMenu(e)}>
            <div className="viewer-toolbar">
              <span className="muted small">
                Email messages parsed from this file (EML/MBOX).
              </span>
              {emails && (
                <span className="muted small">
                  {emails.length} message{emails.length === 1 ? "" : "s"}
                  {emails.some((m) => m.truncated) ? " · truncated" : ""}
                </span>
              )}
            </div>
            {emailLoading && <div className="muted pad">Parsing email messages…</div>}
            {emailErr && <div className="muted pad">{emailErr}</div>}
            {emails && emails.length === 0 && (
              <div className="muted pad">No messages were parsed from this file. Note: PST/OST is not supported.</div>
            )}
            {emails && emails.length > 0 && (
              <div className="mail-list">
                {emails.map((m) => {
                  const open = expandedMail === m.index;
                  return (
                    <div key={m.index} className={"mail-card" + (open ? " open" : "")}>
                      <button
                        className="mail-head"
                        aria-expanded={open}
                        onClick={() => setExpandedMail(open ? null : m.index)}
                      >
                        <span className="mail-subj">{m.subject || "(no subject)"}</span>
                        <span className="mail-from mono">{m.from || "—"}</span>
                        <span className="mail-date mono">{m.date || "—"}</span>
                        <span className="muted small">
                          {m.attachments.length > 0 ? `${m.attachments.length} attachment${m.attachments.length === 1 ? "" : "s"}` : ""}
                        </span>
                      </button>
                      {open && (
                        <div className="mail-body">
                          <dl className="mail-meta">
                            <dt>From</dt><dd className="mono">{m.from || "—"}</dd>
                            <dt>To</dt><dd className="mono">{m.to || "—"}</dd>
                            {m.cc && (<><dt>Cc</dt><dd className="mono">{m.cc}</dd></>)}
                            <dt>Date</dt><dd className="mono">{m.date || "—"}</dd>
                            {m.message_id && (<><dt>Message-ID</dt><dd className="mono">{m.message_id}</dd></>)}
                            <dt>Size</dt><dd className="mono">{fmtSize(m.raw_size)}{m.truncated ? " · truncated" : ""}</dd>
                          </dl>
                          {m.body_text ? (
                            <pre className="textview mail-text">{m.body_text}</pre>
                          ) : m.body_html ? (
                            <pre className="textview mail-text">{m.body_html}</pre>
                          ) : (
                            <div className="muted small pad">(empty body)</div>
                          )}
                          {m.attachments.length > 0 && (
                            <div className="mail-attachments">
                              <div className="pv-group-title">Attachments</div>
                              {m.attachments.map((a, i) => (
                                <div key={`${a.name}-${i}`} className="mail-attach">
                                  <span className="mono">{a.name || "(unnamed)"}</span>
                                  <span className="muted small">{a.mime} · {fmtSize(a.size)}</span>
                                  {a.preview_text && (
                                    <pre className="textview mail-attach-prev">{a.preview_text}</pre>
                                  )}
                                </div>
                              ))}
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </div>
      </div>
    </div>
  );
}
