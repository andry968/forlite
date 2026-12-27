import { useEffect, useRef, useState } from "react";
import { api, type VersionInfo } from "./api";
import {
  OFFLINE_UPDATE_MESSAGE,
  REPO_URL,
  checkUpdateForUi,
  installAndRelaunch,
  installDebUpdate,
  isTauri,
  openExternalUrl,
  type UpdateNotice,
} from "./desktop";
import { Logo } from "./Logo";
import { type OpenMenu } from "./util";
import { SHORTCUTS, SHORTCUT_GROUPS, SHORTCUT_PLATFORM_NOTE } from "./shortcuts";

export type HelpKind = "about" | "shortcuts" | "tools" | "version";

const TOOLS: { tab: string; groups: { sub?: string; items: string[] }[] }[] = [
  {
    tab: "Main",
    groups: [
      {
        sub: "Sources sidebar",
        items: [
          "Add a data source by path or with the Browse dialog; optional LUKS passphrase.",
          "Indexing progress bar driven by server-sent events.",
          "Remove a source from the case (indexed data is removed; the evidence file is not touched).",
          "Toggle the sidebar with the > / < handle or Ctrl+B; Close case returns to the landing page.",
        ],
      },
      {
        sub: "Tree and selection",
        items: [
          "Volume tree with expand all / collapse all, deleted entries marked with a badge.",
          "Up / Down moves the selection through visible rows; a file opens in the right preview pane and Enter expands or collapses the selected folder.",
          "Context menu: Copy, Copy path, Select all (scoped), Download file / Download folder, See in Main.",
          "Downloads write to a host folder chosen in the folder dialog, with overwrite confirmation.",
        ],
      },
      {
        sub: "Search and raw scan",
        items: [
          "Search radio modes: File (names/paths), Content (FTS5 text index), All (names + content).",
          "Raw scan reads raw volume bytes with Aho-Corasick (slack, deleted files, binary), with built-in CTF patterns and an offset detail panel.",
          "Search and raw scan results open in the right preview panel without changing the left panel. Search result context menus include Download file and See in Main.",
          "Raw scan also opens with Ctrl+Shift+R.",
        ],
      },
      {
        sub: "Preview inspector",
        items: [
          "Tabs: Text, Hex, Metadata, Strings, plus contextual Image, Archive, Document, and Email viewers.",
          "Preview tab shortcuts: Alt+Z Text, Alt+X Hex, Alt+C Metadata, Alt+V Strings, Alt+B Image, Alt+N Archive, Alt+M Document, Alt+, Email (when that tab exists).",
          "Binary files in Text show a Force Open button; raw bytes are only rendered after you click it.",
          "Grouped metadata: identity/type, times (created/accessed/modified/changed), lazy SHA-256 + MD5 hashes (cached), mismatch/encrypted badges.",
          "Add and remove tags, add and delete analyst notes. Ctrl+T opens the preview and focuses the tag input; Ctrl+N focuses the note input; Ctrl+H opens the preview and computes hashes.",
          "Ctrl+D downloads the selected file, Ctrl+M jumps to See in Main (outside Main), and Esc cancels editing in a field without clearing half-written text.",
          "Resizable metadata pane; click a result in Timeline, Artifacts, Annotations, Triage, Report, or search to preview it.",
        ],
      },
    ],
  },
  {
    tab: "Overview",
    groups: [
      {
        items: [
          "KPI tiles: Sources, Volumes, Entries, Files, Deleted, Size.",
          "Source selector via the gear button above the KPIs (All sources or one source; OK / Cancel).",
          "Activity timeline hero with allocated vs deleted stacked bars; idle gaps are skipped.",
          "File types donut with a full-chart modal; Per volume histogram; Largest files; Recently modified; Tags; Triage summary pills; Analyst notes.",
          "Banners for indexing in progress, locked LUKS volumes, and source indexing errors.",
        ],
      },
    ],
  },
  {
    tab: "Timeline",
    groups: [
      {
        sub: "List",
        items: [
          "Newest modified first, with size and source; click a row to preview the file. Row context menus include Download file and See in Main.",
          "Up / Down / Home / End move between rows and open each file in the right preview pane; PageUp / PageDown scroll the Timeline List viewport; Enter opens the selected row.",
          "Range filter: set From and To directly in the List toolbar and click Apply range; after drilling from Cluster the same filter is prefilled. Clear filter resets it.",
        ],
      },
      {
        sub: "Cluster",
        items: [
          "Timeline swimlane chart (not a histogram; histograms live in Overview): one horizontal lane per top-level folder over time.",
          "The chart fills the available screen area and keeps a fixed minimum width per time cell; long ranges scroll horizontally inside the chart instead of shrinking, and many lanes scroll vertically.",
          "Allocated blocks use the lane color (vivid, non-red) so each top-level folder is distinct; deleted blocks stay red. Hover shows the cell range and counts.",
          "Click a block to drill to List filtered to that cell's time range.",
        ],
      },
    ],
  },
  {
    tab: "Artifacts",
    groups: [
      {
        sub: "Email",
        items: [
          "Cross-file EML/MBOX message list with date, from, to, subject, attachments, and source path.",
          "Click a message row to open the source file; the Email preview tab parses its messages and attachments (PST/OST is not supported). Row context menus include Download file and See in Main.",
          "Up / Down moves between rows and previews each source file; Enter opens the selected row.",
        ],
      },
      {
        sub: "Web",
        items: [
          "Chrome/Chromium and Firefox History, Downloads, Bookmarks, and Search queries.",
          "Host names extracted from URLs; IP-literal hosts are marked.",
          "Browser databases are read through a temporary copy including WAL/SHM sidecars.",
          "Row context menus include Download file and See in Main. Up / Down moves between rows and previews the source file; Enter opens the selected row.",
        ],
      },
      {
        sub: "Deleted",
        items: [
          "Indexed deleted files from node.deleted=1 with text filter and source filter.",
          "Click a row to preview the file; context menu includes Copy, Download file, and See in Main.",
          "No recovery is performed; carving is a separate signature scan below the list.",
          "Up / Down moves through deleted and carved rows and previews each item; Enter opens the selected row.",
        ],
      },
      {
        sub: "Carved",
        items: [
          "Carve scans readable volumes for JPEG, PNG, PDF, and ZIP signatures natively in Rust (no PhotoRec, no external tools).",
          "Results show type, volume offset, and size with a carved badge; click a row to preview metadata and image, PDF, text, or hex content.",
          "Export a carved file to a host folder chosen in the folder dialog, with overwrite confirmation; evidence stays read-only.",
        ],
      },
    ],
  },
  {
    tab: "Annotations",
    groups: [
      {
        sub: "Tags",
        items: [
          "All tags in the case with path and source; click or use Up / Down to preview. Row context menus include Download file, See in Main, and Delete tag.",
        ],
      },
      {
        sub: "Notes",
        items: [
          "Cross-file analyst notes list with text search and delete; row context menus include Download file, See in Main, and Delete note.",
          "Up / Down moves between notes and previews the linked file; Enter opens the selected note.",
          "Case note editor stored in the case database.",
        ],
      },
    ],
  },
  {
    tab: "Triage",
    groups: [
      {
        items: [
          "Run triage across all sources or the selected source; optional scan of logical volume bytes.",
          "Rules… modal edits custom interesting-file rules (extension, exact name, path substring).",
          "Sections: Flags, Suspicious names, Extension mismatch, Encrypted, Interesting files, Deleted files.",
          "Click a finding to preview the file or mark an offset; context menus include Download file and See in Main.",
          "Up / Down / PageUp / PageDown / Home / End move through findings and preview each file; Enter opens the selected finding.",
        ],
      },
    ],
  },
  {
    tab: "Report",
    groups: [
      {
        items: [
          "Interactive report built from JSON: sources and volumes, totals, timeline range, tags, notes, and triage findings.",
          "Click a path in the report to preview the file.",
          "Download the report as Markdown, HTML, or JSON.",
        ],
      },
    ],
  },
  {
    tab: "MCP",
    groups: [
      {
        items: [
          "Connect AI agents over MCP: server status, case, port, state file, command, and env.",
          "Harnesses: Install & connect or Disconnect supported MCP clients (configs are backed up).",
          "Manual config: copy JSON snippets for clients that are not listed.",
        ],
      },
    ],
  },
  {
    tab: "Help",
    groups: [
      {
        items: [
          "About: purpose and version of this Forlite build.",
          "Shortcuts: keyboard shortcuts generated from the shortcut registry.",
          "Tools: this catalog of features by tab and sub-tab.",
          "Version: current version from /api/version, repository link, and update check.",
          "About › Open MCP setup: jumps to the MCP tab.",
        ],
      },
    ],
  },
];

export function HelpView({
  tab,
  onTabChange,
  version,
  openMenu,
  onOpenMcp,
}: {
  tab: HelpKind;
  onTabChange: (t: HelpKind) => void;
  version: string;
  openMenu: OpenMenu;
  onOpenMcp: () => void;
}) {
  const tabs: [HelpKind, string][] = [
    ["about", "About"],
    ["shortcuts", "Shortcuts"],
    ["tools", "Tools"],
    ["version", "Version"],
  ];
  return (
    <div className="help-wrap" data-scope="help">
      <div className="triage-toolbar">
        <div className="subtabs" role="tablist" aria-label="Help categories">
          {tabs.map(([id, label]) => (
            <button
              key={id}
              className={"subtab" + (tab === id ? " active" : "")}
              onClick={() => onTabChange(id)}
              aria-pressed={tab === id}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {tab === "about" && (
        <div className="help-body" data-scope="help-about" onContextMenu={(e) => openMenu(e)}>
          <section className="help-card help-about-head">
            <div className="help-brand">
              <Logo size={40} className="help-logo" alt="Forlite logo" />
            </div>
            <p>
              Forlite is a lightweight forensic tool for local investigations: open a case, index evidence
              images, and inspect their contents without a JVM or external search server.
            </p>
          </section>

          <section className="help-card">
            <h3>What it does</h3>
            <ul>
              <li>Runs locally on 127.0.0.1 and works offline; there is no telemetry or cloud service.</li>
              <li>Evidence is read-only. Case data lives in a separate SQLite database; only the export dialog writes to a host folder you choose.</li>
              <li>Native image readers (raw, VDI, VMDK, qcow2) and native filesystem readers (ext2/3/4, squashfs, cpio, NTFS, FAT, exFAT), with LVM2 and LUKS1/LUKS2 unlocked in memory only.</li>
              <li>SQLite + FTS5 indexing, cross-source search, timeline List and Cluster, overview dashboard.</li>
              <li>Artifacts: Email (EML/MBOX), Web (Chrome/Firefox history, downloads, bookmarks, search), Deleted files, and native Carved files (JPEG/PNG/PDF/ZIP).</li>
              <li>Forensics: extension mismatch, encryption detection, interesting-file rules, analyst notes and tags, triage, and reports (Markdown/HTML/JSON).</li>
              <li>Case-first flow: Open case / New case landing page, then the workspace tabs Main, Overview, Timeline, Artifacts, Annotations, Triage, Report, MCP, and Help.</li>
            </ul>
          </section>

          <section className="help-card">
            <h3>AI agent access (MCP)</h3>
            <p>
              Connect MCP clients such as Claude Code, Claude Desktop, Cursor, Codex, OpenCode, hermes-agent,
              or pi to the open case through <code>forlite-mcp</code>. Tool calls stay read-only on evidence;
              only tags and notes can be added, and every call is written to the case audit log.
            </p>
            <button className="btn btn-primary" onClick={onOpenMcp}>
              Open MCP tab
            </button>
          </section>

        </div>
      )}

      {tab === "shortcuts" && (
        <div className="help-body" data-scope="help-shortcuts" onContextMenu={(e) => openMenu(e)}>
          <div className="help-note">{SHORTCUT_PLATFORM_NOTE}</div>
          {SHORTCUT_GROUPS.map((group) => {
            const list = SHORTCUTS.filter((s) => s.group === group);
            if (list.length === 0) return null;
            return (
              <section key={group} className="help-card">
                <h3>{group}</h3>
                <table className="tbl help-shortcuts-tbl">
                  <colgroup>
                    <col className="col-keys" />
                    <col />
                  </colgroup>
                  <thead>
                    <tr>
                      <th>Shortcut</th>
                      <th>Action</th>
                    </tr>
                  </thead>
                  <tbody>
                    {list.map((s) => (
                      <tr key={s.id} className="row">
                        <td>
                          <kbd className="kbd">{s.keys}</kbd>
                        </td>
                        <td>
                          <div>{s.label}</div>
                          {s.note && <div className="muted small">{s.note}</div>}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </section>
            );
          })}
        </div>
      )}

      {tab === "tools" && (
        <div className="help-body" data-scope="help-tools" onContextMenu={(e) => openMenu(e)}>
          {TOOLS.map((t) => (
            <section key={t.tab} className="help-card">
              <h3>{t.tab}</h3>
              {t.groups.map((g, gi) => (
                <div key={gi} className="help-tool-group">
                  {g.sub && <div className="help-tool-sub">{g.sub}</div>}
                  <ul>
                    {g.items.map((it, i) => (
                      <li key={i}>{it}</li>
                    ))}
                  </ul>
                </div>
              ))}
            </section>
          ))}
        </div>
      )}

      {tab === "version" && (
        <VersionView version={version} openMenu={openMenu} />
      )}
    </div>
  );
}

function VersionView({ version, openMenu }: { version: string; openMenu: OpenMenu }) {
  const [info, setInfo] = useState<VersionInfo | null>(null);
  const [notice, setNotice] = useState<UpdateNotice | null>(null);
  const [status, setStatus] = useState<string>("");
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const updateRef = useRef<Awaited<ReturnType<typeof import("@tauri-apps/plugin-updater").check>>>(null);

  useEffect(() => {
    let alive = true;
    api<VersionInfo>("/api/version")
      .then((v) => {
        if (alive) setInfo(v);
      })
      .catch(() => {
        /* fall back to the workspace version */
      });
    return () => {
      alive = false;
    };
  }, []);

  const currentVersion = info?.version ?? version;
  const repo = info?.repo ?? REPO_URL;
  const desktop = isTauri();

  const onCheck = async () => {
    if (checking || installing) return;
    setChecking(true);
    setError(null);
    setStatus("Checking for updates…");
    setNotice(null);
    try {
      const out = await checkUpdateForUi();
      if (out.status === "offline") {
        setStatus("");
        window.alert(OFFLINE_UPDATE_MESSAGE);
      } else if (out.status === "up-to-date") {
        setStatus(`Forlite v${currentVersion} is up to date.`);
      } else {
        updateRef.current = out.update ?? null;
        setNotice(out.notice);
        setStatus("");
      }
    } catch {
      setStatus("");
      window.alert(OFFLINE_UPDATE_MESSAGE);
    } finally {
      setChecking(false);
    }
  };

  const onInstall = async () => {
    const n = notice;
    if (!n || installing) return;
    setError(null);
    const upd = updateRef.current;
    if (n.mode === "deb") {
      if (!n.debUrl || !n.debSignature) {
        setError("This release does not include a signed .deb update. Open the release page to install it manually.");
        return;
      }
      setInstalling(true);
      setStatus("Downloading update…");
      try {
        await installDebUpdate(n.debUrl, n.debSignature, n.version, (text) => setStatus(text));
      } catch (e) {
        setInstalling(false);
        setStatus("");
        setError(`Update failed: ${String(e)}`);
      }
      return;
    }
    if ((n.mode !== "appimage" && n.mode !== "nsis") || !upd) {
      const target = n.releaseUrl;
      try {
        await openExternalUrl(target);
      } catch (e) {
        setError(String(e));
      }
      setStatus(
        n.mode === "web"
          ? "Web mode does not self-update. The release page was opened; download the new build and restart."
          : n.mode === "portable"
            ? "The portable build does not self-update. The release page was opened; download the new portable zip and replace this folder manually."
            : n.mode === "dev"
              ? "This build is not an installed package, so it cannot self-update. The release page was opened."
              : "The .deb package does not self-update. The release page was opened; install the new .deb to upgrade."
      );
      return;
    }
    setInstalling(true);
    setStatus("Downloading update…");
    try {
      await installAndRelaunch(upd, (text) => setStatus(text));
    } catch (e) {
      setInstalling(false);
      setStatus("");
      setError(`Update failed: ${String(e)}`);
    }
  };

  return (
    <div className="help-body" data-scope="help-version" onContextMenu={(e) => openMenu(e)}>
      <section className="help-card help-about-head">
        <div className="help-brand">
          <Logo size={56} className="help-logo" alt="Forlite logo" />
        </div>
        <div className="help-kv">
          <span>Current version</span>
          <b className="mono">v{info?.version ?? version ?? "unknown"}</b>
        </div>
        <div className="help-kv">
          <span>Repository</span>
          <a
            href={repo}
            className="link"
            onClick={(e) => {
              e.preventDefault();
              void openExternalUrl(repo);
            }}
          >
            {repo}
          </a>
        </div>
        <div className="version-actions">
          <button className="btn btn-primary" onClick={() => void onCheck()} disabled={checking || installing}>
            {checking ? "Checking…" : "Check update"}
          </button>
          {notice && (
            <button className="btn" onClick={() => void onInstall()} disabled={installing}>
              {installing ? "Updating…" : "Update now"}
            </button>
          )}
        </div>
        {!desktop && (
          <p className="muted small">
            Web mode: check for a newer release here; download and install the new build manually.
          </p>
        )}
        {status && <div className="version-status">{status}</div>}
        {error && <div className="landing-error" role="alert">{error}</div>}
      </section>
      {notice && (
        <section className="help-card">
          <h3>Update available: v{notice.version}</h3>
          {notice.date && <div className="muted small">Published {notice.date}</div>}
          {notice.notes && <pre className="version-notes">{notice.notes}</pre>}
          <p className="muted small">
            {notice.mode === "appimage"
              ? "Update now downloads the new AppImage, verifies its signature, installs it, and relaunches Forlite."
              : notice.mode === "deb"
                ? "Update now downloads the new .deb, verifies its signature, asks for administrator permission (pkexec), installs it with apt-get, and restarts Forlite."
                : notice.mode === "nsis"
                  ? "Update now downloads the new Windows installer, verifies its signature, installs it per-user, and relaunches Forlite."
                  : notice.mode === "portable"
                    ? "The portable build does not self-update. Open the release page, download the new portable zip, and replace this folder manually."
                    : "Open the release page to download the new package and install it manually."}
          </p>
        </section>
      )}
    </div>
  );
}
