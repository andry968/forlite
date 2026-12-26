import { useCallback, useEffect, useState } from "react";
import { api, token, type CaseInfo, type CaseList } from "./api";
import { BrowseDialog } from "./BrowseDialog";
import { Logo } from "./Logo";
import { fmtDate, ProgressBar } from "./util";

// Monochrome landing icons: white fill with a graphite outline.
function PlusChoiceIcon() {
  return (
    <svg className="choice-svg" viewBox="0 0 24 24" fill="#fff" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M12 5v14M5 12h14" />
    </svg>
  );
}

function FolderChoiceIcon() {
  return (
    <svg className="choice-svg" viewBox="0 0 24 24" fill="#fff" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
    </svg>
  );
}

type View = "home" | "new" | "open";

export function Landing({ onEnter }: { onEnter: () => void }) {
  const [view, setView] = useState<View>("home");
  const [list, setList] = useState<CaseList | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [title, setTitle] = useState("");
  const [path, setPath] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [browseOpen, setBrowseOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [openingId, setOpeningId] = useState<string | null>(null);
  const [deleteReq, setDeleteReq] = useState<CaseInfo | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [progress, setProgress] = useState<{ stage: string; done: number; total: number } | null>(null);

  // Listen for indexing progress SSE while creating a case with evidence.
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
      if (data && data.type === "source" && data.state === "progress") {
        setProgress({
          stage: String(data.stage ?? "indexing evidence"),
          done: Number(data.done ?? 0),
          total: Number(data.total ?? 0),
        });
      }
    };
    es.addEventListener("change", onChange as EventListener);
    return () => {
      es.removeEventListener("change", onChange as EventListener);
      es.close();
    };
  }, []);

  const refresh = useCallback(async () => {
    try {
      const r = await api<CaseList>("/api/cases");
      setList(r);
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ""));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh, view]);

  const createCase = async () => {
    if (!title.trim()) {
      setError("Case name is required");
      return;
    }
    setCreating(true);
    setError(null);
    setProgress(path.trim() ? { stage: "starting", done: 0, total: 100 } : null);
    try {
      const body: Record<string, unknown> = { title: title.trim(), path: path.trim() };
      if (passphrase) body.passphrase = passphrase;
      await api("/api/cases", { method: "POST", body: JSON.stringify(body) });
      setPassphrase("");
      setProgress(null);
      onEnter();
    } catch (e) {
      setProgress(null);
      setError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setCreating(false);
    }
  };

  const openCase = async (id: string) => {
    setOpeningId(id);
    setError(null);
    try {
      await api(`/api/cases/${encodeURIComponent(id)}/open`, { method: "POST" });
      onEnter();
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setOpeningId(null);
    }
  };

  const deleteCase = async () => {
    const c = deleteReq;
    if (!c || deletingId) return;
    setDeletingId(c.id);
    setError(null);
    try {
      await api(`/api/cases/${encodeURIComponent(c.id)}`, { method: "DELETE" });
      setDeleteReq(null);
      await refresh();
    } catch (e) {
      setDeleteReq(null);
      setError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      setDeletingId(null);
    }
  };

  useEffect(() => {
    if (!deleteReq) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !deletingId) setDeleteReq(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [deleteReq, deletingId]);

  const renderList = () => {
    if (loading) return <div className="muted pad">Loading saved cases…</div>;
    if (!list || list.cases.length === 0) {
      return <div className="muted pad">No saved cases yet. Create a new case to start.</div>;
    }
    return (
      <div className="case-list">
        {list.cases.map((c) => (
          <div key={c.id} className="case-card">
            <div className="case-card-main">
              <div className="case-card-title">
                <span title={c.title}>{c.title}</span>
                {list.active === c.id && <span className="btag">open</span>}
              </div>
              <div className="case-card-meta mono">
                {c.source_count} {c.source_count === 1 ? "evidence source" : "evidence sources"} · modified{" "}
                {fmtDate(c.updated_at)}
              </div>
            </div>
            <div className="case-card-actions">
              <button
                className="btn btn-primary small"
                disabled={openingId !== null}
                onClick={() => void openCase(c.id)}
              >
                {openingId === c.id ? "Opening…" : "Open"}
              </button>
              <button
                className="btn small"
                disabled={list.active === c.id || openingId !== null}
                title={list.active === c.id ? "Close the case before deleting it" : "Delete this saved case"}
                onClick={() => setDeleteReq(c)}
              >
                Delete
              </button>
            </div>
          </div>
        ))}
      </div>
    );
  };

  return (
    <div className="landing">
      {error && (
        <div className="landing-error" role="alert" onClick={() => setError(null)} title="Click to dismiss">
          {error}
        </div>
      )}

      {view === "home" && (
        <div className="landing-home">
          <div className="landing-brandpane">
            <Logo size={320} className="landing-logo" alt="Forlite logo" />
          </div>
          <div className="landing-choosepane">
            <h1 className="landing-title">Choose a case</h1>
            <p className="landing-sub">
              Start a new case with an evidence image, or reopen a saved case. No host step, no wizard.
            </p>
            <div className="landing-choices">
              <button className="landing-choice" onClick={() => setView("new")}>
                <div className="choice-icon" aria-hidden="true"><PlusChoiceIcon /></div>
                <div className="choice-copy">
                  <div className="choice-title">New Case</div>
                  <div className="choice-desc muted">Name the case, pick an evidence image, and start indexing immediately.</div>
                </div>
              </button>
              <button className="landing-choice" onClick={() => setView("open")}>
                <div className="choice-icon" aria-hidden="true"><FolderChoiceIcon /></div>
                <div className="choice-copy">
                  <div className="choice-title">Open Case</div>
                  <div className="choice-desc muted">
                    {list ? `${list.cases.length} saved ${list.cases.length === 1 ? "case" : "cases"} in the cases folder` : "Browse saved cases"}
                  </div>
                </div>
              </button>
            </div>
          </div>
        </div>
      )}

      {view === "new" && (
        <div className="landing-body">
          <div className="landing-head-row">
            <button className="btn small" onClick={() => setView("home")}>
              ← Back
            </button>
            <h1 className="landing-title">New case</h1>
          </div>
          <div className="newcase-form">
            <label className="field">
              <span>Case name</span>
              <input
                className="input"
                placeholder="e.g. CTF challenge / laptop disk"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                disabled={creating}
                autoFocus
              />
            </label>
            <label className="field">
              <span>Evidence image path (optional)</span>
              <div className="path-pick-row">
                <input
                  className="input mono"
                  placeholder="/path/to/image.img"
                  value={path}
                  onChange={(e) => setPath(e.target.value)}
                  disabled={creating}
                />
                <button className="btn browse-btn" onClick={() => setBrowseOpen(true)} disabled={creating}>
                  Browse…
                </button>
              </div>
            </label>
            <label className="field">
              <span>LUKS passphrase (optional)</span>
              <input
                className="input"
                type="password"
                placeholder="Only if the image has a LUKS volume to unlock now"
                value={passphrase}
                onChange={(e) => setPassphrase(e.target.value)}
                disabled={creating}
              />
            </label>
            {creating && path.trim() && (
              <ProgressBar
                stage={progress?.stage ?? "preparing evidence"}
                done={progress?.done ?? 0}
                total={progress?.total ?? 100}
              />
            )}
            <div className="newcase-actions">
              <button className="btn" onClick={() => setView("home")} disabled={creating}>
                Cancel
              </button>
              <button className="btn btn-primary" onClick={() => void createCase()} disabled={creating}>
                {creating ? "Creating & indexing…" : "Create case"}
              </button>
            </div>
            <p className="muted small">
              The case file lists no evidence writes; all images stay read-only. Passwords are kept in memory only.
            </p>
          </div>
        </div>
      )}

      {view === "open" && (
        <div className="landing-body">
          <div className="landing-head-row">
            <button className="btn small" onClick={() => setView("home")}>
              ← Back
            </button>
            <h1 className="landing-title">Open case</h1>
            <div className="spacer" />
            <button className="btn small" onClick={() => void refresh()}>
              Refresh
            </button>
          </div>
          {renderList()}
        </div>
      )}

      {browseOpen && (
        <BrowseDialog
          initialPath={path}
          onClose={() => setBrowseOpen(false)}
          onPick={(p) => {
            setPath(p);
            setBrowseOpen(false);
          }}
        />
      )}

      {deleteReq && (
        <div
          className="modal-backdrop"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget && !deletingId) setDeleteReq(null);
          }}
        >
          <div
            className="modal confirm-modal"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="confirm-delete-case-title"
            aria-describedby="confirm-delete-case-desc"
          >
            <div className="modal-head">
              <h3 id="confirm-delete-case-title">Delete saved case?</h3>
            </div>
            <div className="confirm-body" id="confirm-delete-case-desc">
              <p>
                Delete saved case <b title={deleteReq.title}>{deleteReq.title}</b>?
              </p>
              <p className="muted small">
                This removes the saved case database and its cached artifacts from the cases folder.
                The original evidence files on disk are not touched.
              </p>
            </div>
            <div className="confirm-actions">
              <button className="btn" onClick={() => setDeleteReq(null)} disabled={!!deletingId}>
                Cancel
              </button>
              <button
                className="btn btn-danger"
                onClick={() => void deleteCase()}
                disabled={!!deletingId}
              >
                {deletingId ? "Deleting…" : "Delete case"}
              </button>
            </div>
          </div>
        </div>
      )}
      <div className="landing-foot muted small">
        local 127.0.0.1 · evidence is read-only
      </div>
    </div>
  );
}
