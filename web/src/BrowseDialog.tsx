import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type BrowseEntry, type BrowseResult } from "./api";
import { FileIcon, FolderIcon, fmtSize } from "./util";

export function BrowseDialog({
  initialPath,
  onClose,
  onPick,
  mode = "any",
  title,
}: {
  initialPath: string;
  onClose: () => void;
  onPick: (p: string) => void;
  mode?: "any" | "folder";
  title?: string;
}) {
  const [data, setData] = useState<BrowseResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [pathInput, setPathInput] = useState(initialPath);
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [picked, setPicked] = useState<BrowseEntry | null>(null);
  const [newFolder, setNewFolder] = useState("");
  const [creating, setCreating] = useState(false);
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

  const createFolder = async () => {
    const name = newFolder.trim();
    if (!name || !data) return;
    setCreating(true);
    try {
      const r = await api<{ path: string }>("/api/mkdir", {
        method: "POST",
        body: JSON.stringify({ path: data.path, name }),
      });
      setNewFolder("");
      await load(r.path);
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setCreating(false);
    }
  };

  const folderWritable = data?.writable !== false;

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal browse-modal" role="dialog" aria-modal="true" aria-label={title ?? "Select evidence file or folder"}>
        <div className="modal-head">
          <h3>{title ?? (mode === "folder" ? "Select destination folder" : "Select evidence file or folder")}</h3>
          <div className="spacer" />
          <button className="btn small" onClick={onClose}>
            Close
          </button>
        </div>
        <div className="browse-pathrow">
          <button
            className="btn small"
            disabled={!data?.parent}
            onClick={() => data?.parent && void load(data.parent)}
            title="Go up one folder"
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
            placeholder="/path/to/folder-or-image"
            aria-label="Folder path"
            spellCheck={false}
          />
          <button className="btn" onClick={() => void load(pathInput)} disabled={loading}>
            Open
          </button>
        </div>
        {error && <div className="browse-err">{error}</div>}
        <div className="browse-body">
          <div className="browse-side">
            <div className="browse-side-title">QUICK LOCATIONS</div>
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
                placeholder="Filter names in this folder…"
                aria-label="Filter names"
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
            <div className="browse-tools browse-new-folder">
              <input
                className="input"
                placeholder="New folder name…"
                aria-label="New folder name"
                value={newFolder}
                onChange={(e) => setNewFolder(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void createFolder();
                }}
                disabled={creating || !folderWritable}
              />
              <button className="btn small" onClick={() => void createFolder()} disabled={creating || !newFolder.trim() || !folderWritable}>
                {creating ? "Creating…" : "New folder"}
              </button>
              {!folderWritable && <span className="muted small">not writable</span>}
            </div>
            <div className="browse-list">
              {loading && <div className="muted pad">Reading folder…</div>}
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
                    tabIndex={0}
                    onClick={() => {
                      if (e.is_dir) void load(e.path);
                      else if (mode === "any") setPicked(e);
                    }}
                    onKeyDown={(ev) => {
                      if (ev.key === "Enter") {
                        if (e.is_dir) void load(e.path);
                        else if (mode === "any") setPicked(e);
                      }
                    }}
                    onDoubleClick={() => {
                      if (!e.is_dir && mode === "any") onPick(e.path);
                    }}
                  >
                    {e.is_dir ? <FolderIcon /> : <FileIcon />}
                    <span className="bname">
                      {e.name}
                      {e.symlink && <span className="bmuted"> · link</span>}
                    </span>
                    {e.is_image && <span className="btag">image</span>}
                    {e.is_dir && e.writable && <span className="btag">writable</span>}
                    {!e.is_dir && <span className="bsize">{fmtSize(e.size)}</span>}
                  </div>
                ))}
              {!loading && entries.length === 0 && (
                <div className="muted pad">
                  {data && data.entries.length > 0 ? "(no matches for filter)" : "(empty folder)"}
                </div>
              )}
              {data?.truncated && (
                <div className="muted pad small">Too many entries; list truncated to 5000.</div>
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
            disabled={!data || (mode === "folder" && !folderWritable)}
            onClick={() => data && onPick(data.path)}
            title={
              mode === "folder" && !folderWritable
                ? "This folder is not writable"
                : "Use the folder that is currently open"
            }
          >
            {mode === "folder" ? "Select this folder" : "Select this folder"}
          </button>
          {mode === "any" && (
            <button
              className="btn btn-primary"
              disabled={!picked}
              onClick={() => picked && onPick(picked.path)}
              title="Use the selected file (or double-click a file)"
            >
              Select file
            </button>
          )}
          {mode === "folder" && (
            <button
              className="btn btn-primary"
              disabled={!data || !folderWritable}
              onClick={() => data && onPick(data.path)}
            >
              Save here
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
