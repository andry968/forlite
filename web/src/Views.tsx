import { useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  apiText,
  type CaseState,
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
} from "./util";

const rowProps = (fn: () => void) => ({
  tabIndex: 0,
  onClick: fn,
  onKeyDown: (e: React.KeyboardEvent) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      fn();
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

// ---------------- Search ----------------

export function SearchView({
  results,
  mode,
  onOpen,
  seeInMain,
  openMenu,
}: {
  results: Node[] | null;
  mode: "file" | "content" | "all";
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
}) {
  if (results === null) return <div className="muted pad">Searching…</div>;
  if (results.length === 0)
    return (
      <div className="muted pad">
        {mode === "content" ? "No matching file contents." : "No matching names or paths."}
      </div>
    );
  return (
    <div
      className="tablewrap"
      data-scope="search"
      onContextMenu={(e) => openMenu(e)}
    >
      <div className="result-head">{results.length} results</div>
      <table className="tbl">
        <colgroup>
          <col />
          <col className="col-size" />
          <col className="col-src" />
        </colgroup>
        <thead>
          <tr>
            <th>Path</th>
            <th className="num">Size</th>
            <th>Source</th>
          </tr>
        </thead>
        <tbody>
          {results.map((n) => (
            <tr
              key={`${n.source_id}-${n.volume_id}-${n.id}-${n.path}`}
              className={"row" + (n.deleted ? " deleted" : "")}
              {...rowProps(() => onOpen(n))}
              onContextMenu={(e) =>
                openMenu(e, {
                  copyText: n.path,
                  extra: [seeInMainItem(n, seeInMain)],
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
          ))}
        </tbody>
      </table>
    </div>
  );
}

// ---------------- Timeline ----------------

export function TimelineView({
  events,
  onOpen,
  seeInMain,
  openMenu,
}: {
  events: TimelineEvent[] | null;
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
}) {
  if (events === null) return <div className="muted pad">Loading timeline…</div>;
  if (events.length === 0)
    return <div className="muted pad">No files with a modified time (or all are deleted/outside the range).</div>;
  const toNode = (ev: TimelineEvent): Node => ({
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
  });
  return (
    <div
      className="tablewrap"
      data-scope="timeline"
      onContextMenu={(e) => openMenu(e)}
    >
      <div className="result-head">{events.length} events (newest modified first)</div>
      <table className="tbl timeline-tbl">
        <colgroup>
          <col className="col-time" />
          <col />
          <col className="col-size" />
          <col className="col-src" />
        </colgroup>
        <thead>
          <tr>
            <th>Time</th>
            <th>Name / Path</th>
            <th className="num">Size</th>
            <th>Source</th>
          </tr>
        </thead>
        <tbody>
          {events.map((ev) => {
            const n = toNode(ev);
            return (
              <tr
                key={`${ev.volume_id}-${ev.node_id}`}
                className={"row" + (ev.deleted ? " deleted" : "")}
                {...rowProps(() => onOpen(n))}
                onContextMenu={(e) =>
                  openMenu(e, {
                    copyText: `${fmtTime(ev.mtime)}  ${ev.path}  ${fmtSize(ev.size)}  #${ev.source_id}`,
                    extra: [seeInMainItem(n, seeInMain)],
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
          })}
        </tbody>
      </table>
    </div>
  );
}

// ---------------- Tags ----------------

export function TagsView({
  tags,
  onOpen,
  seeInMain,
  openMenu,
}: {
  tags: Tag[] | null;
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
}) {
  if (tags === null) return <div className="muted pad">Loading tags…</div>;
  if (tags.length === 0) return <div className="muted pad">No tags yet. Add one from the file preview panel.</div>;
  const toNode = (t: Tag): Node => ({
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
  });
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
          {tags.map((t) => {
            const n = toNode(t);
            return (
              <tr
                key={t.id}
                className={"row" + (t.deleted ? " deleted" : "")}
                {...rowProps(() => onOpen(n))}
                onContextMenu={(e) =>
                  openMenu(e, {
                    copyText: `${t.label}  ${t.path ?? ""}  #${t.source_id ?? ""}`,
                    extra: [seeInMainItem(n, seeInMain)],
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

export function AnnotationsView({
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
}) {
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
        <TagsView tags={tags} onOpen={onOpen} seeInMain={seeInMain} openMenu={openMenu} />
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
                  {notes.map((nt) => {
                    const n = noteToNode(nt);
                    return (
                      <tr
                        key={nt.id}
                        className={"row" + (nt.deleted ? " deleted" : "")}
                        {...rowProps(() => onOpen(n))}
                        onContextMenu={(e) =>
                          openMenu(e, {
                            copyText: `${nt.path ?? ""}\n${nt.body}`,
                            extra: [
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
}

// ---------------- Triage ----------------

export function TriageView({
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
            <h3>Flags ({res.flags.length})</h3>
            {res.flags.length === 0 && <div className="muted small pad">(no flags found)</div>}
            {res.flags.map((f, i) => {
              const n = flagNode(f);
              return (
                <div
                  key={`${f.value}-${i}`}
                  className={"triage-row" + (n ? " clickable" : "")}
                  {...(n ? rowProps(() => openFlag(f)) : {})}
                  title={n ? "Click to open the file" : ""}
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyText: f.value,
                      extra: [seeInMainItem(n, seeInMain)],
                    })
                  }
                >
                  <code className="flag-val">{f.value}</code>
                  <span className="muted small">{flagLocationText(f)}</span>
                </div>
              );
            })}
          </div>
          <div className="triage-sec">
            <h3>Suspicious names ({res.suspicious.length})</h3>
            {res.suspicious.length === 0 && <div className="muted small pad">(no suspicious names)</div>}
            {res.suspicious.map((n, i) => {
              const node = findingNode(n.source_id, n.volume_id, n.path, n.node_id, n.deleted, n.size);
              return (
                <div
                  key={`${n.node_id}-${i}`}
                  className="triage-row clickable"
                  {...rowProps(() => openName(n))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyText: `${n.reason}  src${n.source_id}:${n.path}`,
                      extra: [seeInMainItem(node, seeInMain)],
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
              return (
                <div
                  key={`${m.node_id}-${i}`}
                  className="triage-row clickable"
                  {...rowProps(() => openMismatch(m))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyText: `${m.reason}  src${m.source_id}:${m.path}`,
                      extra: [seeInMainItem(node, seeInMain)],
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
              return (
                <div
                  key={`${e.node_id}-${i}`}
                  className="triage-row clickable"
                  {...rowProps(() => openEncrypted(e))}
                  title="Click to open the file"
                  onContextMenu={(ev) =>
                    openMenu(ev, {
                      copyText: `${e.reason}  src${e.source_id}:${e.path}`,
                      extra: [seeInMainItem(node, seeInMain)],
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
              return (
                <div
                  key={`${n.node_id}-${i}`}
                  className="triage-row clickable"
                  {...rowProps(() => openName(n))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyText: `${n.reason}  src${n.source_id}:${n.path}`,
                      extra: [seeInMainItem(node, seeInMain)],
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
              return (
                <div
                  key={`${d.node_id}-${i}`}
                  className="triage-row clickable"
                  {...rowProps(() => openDeleted(d))}
                  title="Click to open the file"
                  onContextMenu={(e) =>
                    openMenu(e, {
                      copyText: `src${d.source_id}:${d.path}`,
                      extra: [seeInMainItem(node, seeInMain)],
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
}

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
      const r = await apiText(`/api/report?${paramsFor("json").toString()}`);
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
      const r = await apiText(`/api/report?${paramsFor(fmt).toString()}`);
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
          <select
            className="input mini-select"
            value={fmt}
            aria-label="Download format"
            onChange={(e) => setFmt(e.target.value as "md" | "html" | "json")}
          >
            <option value="md">Markdown</option>
            <option value="html">HTML</option>
            <option value="json">JSON</option>
          </select>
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
                    onContextMenu={(e) => openMenu(e, { copyText: t.path })}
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
              onContextMenu={(e) => openMenu(e, { copyText: n.path })}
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
              onContextMenu={(e) => openMenu(e, { copyText: m.path })}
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
              onContextMenu={(ev) => openMenu(ev, { copyText: e.path })}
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
              onContextMenu={(e) => openMenu(e, { copyText: n.path })}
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
                  onContextMenu={(e) => openMenu(e, { copyText: `${n.path}: ${n.body}` })}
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
              onContextMenu={(e) => openMenu(e, { copyText: d.path })}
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

export function GrepView({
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
    <div
      className="tablewrap"
      data-scope="rawscan"
      onContextMenu={(e) => openMenu(e)}
    >
      <table className="tbl rawscan-tbl">
        <colgroup>
          <col className="col-srcfile" />
          <col className="col-offset" />
          <col className="col-pattern" />
          <col />
        </colgroup>
        <thead>
          <tr>
            <th>Source</th>
            <th>Offset</th>
            <th>Pattern</th>
            <th>Context</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(({ s, h, j }) => {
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
          })}
        </tbody>
      </table>
    </div>
  );
}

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
  openMenu: OpenMenu;
}) {
  const [extOpen, setExtOpen] = useState(false);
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
  const triageItems = [
    { key: "flags", label: "flags", count: data.triage.flags },
    { key: "suspicious", label: "suspicious", count: data.triage.suspicious },
    { key: "deleted", label: "deleted", count: data.triage.deleted_files },
    { key: "mismatch", label: "mismatch", count: data.triage.mismatch },
    { key: "encrypted", label: "encrypted", count: data.triage.encrypted },
    { key: "interesting", label: "interesting", count: data.triage.interesting },
  ];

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
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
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
        <button className="kpi clickable" onClick={() => onGoto("main")} title="Open Main">
          <label>Sources</label><b>{data.sources}</b>
        </button>
        <button className="kpi clickable" onClick={() => onGoto("main")} title="Open Main">
          <label>Volumes</label><b>{data.volumes}</b>
        </button>
        <div className="kpi"><label>Entries</label><b>{data.entries.toLocaleString()}</b></div>
        <div className="kpi"><label>Files</label><b>{data.files.toLocaleString()}</b></div>
        <button className="kpi clickable" onClick={() => onGoto("timeline")} title="Open Timeline">
          <label>Deleted</label><b>{data.deleted.toLocaleString()}</b>
        </button>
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
              · activity buckets, idle gaps skipped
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
                style={{ gridTemplateColumns: `repeat(${hist.length}, minmax(26px, 1fr))` }}
                role="img"
                aria-label="Timeline activity by active bucket"
              >
                {hist.map((b, i) => {
                  const total = b.allocated + b.deleted;
                  const h = Math.max(2, (total / histMax) * 100);
                  const tick = activityTick(b.start, hourly, daily);
                  const show = hist.length <= 16 || i % labelEvery === 0 || i === hist.length - 1;
                  const rangeEnd = b.end > b.start + 60 ? ` – ${fmtTime(b.end)}` : "";
                  return (
                    <div
                      key={b.start}
                      className="tl-col"
                      title={`${fmtTime(b.start)}${rangeEnd}: ${b.allocated.toLocaleString()} allocated${b.deleted ? `, ${b.deleted.toLocaleString()} deleted` : ""}`}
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
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" aria-hidden="true">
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
                  style={{ gridTemplateColumns: `repeat(${data.per_volume.length}, minmax(84px, 1fr))` }}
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
          <h3>Tags <span className="muted small">{data.tag_count}</span></h3>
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
          <h3>Triage summary</h3>
          {!data.triage.ran ? (
            <div className="muted small pad">
              Triage has not run yet. <button className="btn small" onClick={() => onGoto("triage")}>Open Triage</button>
            </div>
          ) : (
            <>
              <div className="ov-triage-chips">
                {triageItems.map((it) => (
                  <button
                    key={it.key}
                    className={"ov-pill" + (it.count > 0 ? ` tone-${it.key}` : " zero")}
                    onClick={() => onGoto("triage")}
                    title={`Open Triage: ${it.label}`}
                  >
                    <b>{it.count.toLocaleString()}</b>
                    <span>{it.label}</span>
                  </button>
                ))}
              </div>
              {data.triage.notes.length > 0 && (
                <div className="triage-notes">
                  {data.triage.notes.slice(0, 4).map((n, i) => <div key={i} className="note">{n}</div>)}
                </div>
              )}
            </>
          )}
          <div className="ov-actions">
            <button className="btn small" onClick={() => onGoto("artifacts")}>Open Artifacts</button>
            <button className="btn small" onClick={() => onGoto("report")}>Open Report</button>
          </div>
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

// ---------------- Artifacts (M9) ----------------

export function ArtifactsView({
  initialKind = "email",
  onOpen,
  seeInMain,
  openMenu,
  onError,
}: {
  initialKind?: "email" | "web";
  onOpen: (n: Node) => void;
  seeInMain: (n: Node) => void;
  openMenu: OpenMenu;
  onError: (msg: string) => void;
}) {
  const [kind, setKind] = useState<"email" | "web">(initialKind);
  const [seg, setSeg] = useState<"history" | "downloads" | "bookmarks" | "search">("history");
  const [email, setEmail] = useState<EmailScan | null>(null);
  const [web, setWeb] = useState<WebScan | null>(null);
  const [busy, setBusy] = useState(false);

  const load = async (k: "email" | "web") => {
    setBusy(true);
    try {
      if (k === "email") setEmail(await api<EmailScan>("/api/artifacts/email"));
      else setWeb(await api<WebScan>("/api/artifacts/web"));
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

  const counts = {
    email: email?.messages.length ?? 0,
    history: web?.history.length ?? 0,
    downloads: web?.downloads.length ?? 0,
    bookmarks: web?.bookmarks.length ?? 0,
    search: web?.search.length ?? 0,
  };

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
        </div>
        <div className="spacer" />
        <button className="btn small" onClick={() => void load(kind)} disabled={busy}>
          {busy ? "Scanning…" : "Rescan"}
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
            <div className="tablewrap">
              <table className="tbl artifacts-tbl">
                <colgroup>
                  <col className="col-time" />
                  <col className="col-from" />
                  <col className="col-to" />
                  <col />
                  <col className="col-att" />
                  <col className="col-srcfile" />
                </colgroup>
                <thead>
                  <tr>
                    <th>Date</th>
                    <th>From</th>
                    <th>To</th>
                    <th>Subject</th>
                    <th>Attachments</th>
                    <th>Source / Path</th>
                  </tr>
                </thead>
                <tbody>
                  {email.messages.map((m) => {
                    const n = mkNode(m.source_id, m.volume_id, m.path, m.node_id, m.size);
                    return (
                      <tr
                        key={`${m.node_id}-${m.index}`}
                        className="row"
                        {...rowProps(() => onOpen(n))}
                        onContextMenu={(e) =>
                          openMenu(e, {
                            copyText: `${m.date}  ${m.from}  ${m.to}  ${m.subject}`,
                            extra: [seeInMainItem(n, seeInMain)],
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
                  })}
                </tbody>
              </table>
            </div>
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
              <div className="tablewrap">
                <table className="tbl artifacts-tbl">
                  <thead><tr><th>Time</th><th>URL</th><th>Title</th><th>Host</th><th className="num">Visits</th></tr></thead>
                  <tbody>
                    {web.history.map((h, i) => {
                      const n = mkNode(h.source_id, h.volume_id, h.path, h.node_id);
                      return (
                        <tr key={`${h.node_id}-${i}`} className="row" {...rowProps(() => onOpen(n))}>
                          <td className="mono nowrap">{fmtTime(h.time)}</td>
                          <td className="mono ellip" title={h.url}>{h.url}</td>
                          <td className="ellip" title={h.title}>{h.title || "—"}</td>
                          <td className="mono">{h.host}{h.ip_literal && <span className="reason-chip warn">IP</span>}</td>
                          <td className="num mono">{h.visit_count}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )
          )}
          {web && seg === "downloads" && (
            web.downloads.length === 0 ? <div className="muted pad">No downloads found.</div> : (
              <div className="tablewrap">
                <table className="tbl artifacts-tbl">
                  <thead><tr><th>Time</th><th>URL</th><th>Target path</th><th className="num">Size</th><th>State</th></tr></thead>
                  <tbody>
                    {web.downloads.map((d, i) => {
                      const n = mkNode(d.source_id, d.volume_id, d.path, d.node_id);
                      return (
                        <tr key={`${d.node_id}-${i}`} className="row" {...rowProps(() => onOpen(n))}>
                          <td className="mono nowrap">{fmtTime(d.time)}</td>
                          <td className="mono ellip" title={d.url}>{d.url}</td>
                          <td className="mono ellip" title={d.target_path}>{d.target_path || "—"}</td>
                          <td className="num mono">{d.total_bytes ? fmtSize(d.total_bytes) : "—"}</td>
                          <td>{d.state}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )
          )}
          {web && seg === "bookmarks" && (
            web.bookmarks.length === 0 ? <div className="muted pad">No bookmarks found.</div> : (
              <div className="tablewrap">
                <table className="tbl artifacts-tbl">
                  <thead><tr><th>Title</th><th>URL</th><th>Host</th><th>Folder</th></tr></thead>
                  <tbody>
                    {web.bookmarks.map((b, i) => {
                      const n = mkNode(b.source_id, b.volume_id, b.path, b.node_id);
                      return (
                        <tr key={`${b.node_id}-${i}`} className="row" {...rowProps(() => onOpen(n))}>
                          <td className="ellip" title={b.title}>{b.title || "—"}</td>
                          <td className="mono ellip" title={b.url}>{b.url}</td>
                          <td className="mono">{b.host}{b.ip_literal && <span className="reason-chip warn">IP</span>}</td>
                          <td>{b.folder || "—"}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )
          )}
          {web && seg === "search" && (
            web.search.length === 0 ? <div className="muted pad">No search queries found.</div> : (
              <div className="tablewrap">
                <table className="tbl artifacts-tbl">
                  <thead><tr><th>Time</th><th>Engine</th><th>Query</th><th>URL</th></tr></thead>
                  <tbody>
                    {web.search.map((s, i) => {
                      const n = mkNode(s.source_id, s.volume_id, s.path, s.node_id);
                      return (
                        <tr key={`${s.node_id}-${i}`} className="row" {...rowProps(() => onOpen(n))}>
                          <td className="mono nowrap">{fmtTime(s.time)}</td>
                          <td>{s.engine || "—"}</td>
                          <td className="ellip" title={s.query}>{s.query}</td>
                          <td className="mono ellip" title={s.url}>{s.url}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )
          )}
        </>
      )}
    </div>
  );
}
