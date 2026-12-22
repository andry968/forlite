# Forlite — a lightweight Autopsy remake

Replace legacy Autopsy: open an evidence image and inspect its contents
immediately, with no JVM, no Solr, and no "Add Host" step.

Status: **M12 complete** — local MCP bridge for AI agents: new `crates/formcp`
(`forlite-mcp`, stdio transport) exposes 13 read-mostly tools (11 read-only +
`add_tag`/`add_note`), 3 resources, and 3 prompts for the currently open case;
`forserver` serves header-only token endpoints under `/api/mcp/*` and writes
`~/.forlite/active.json` atomically (0700/0600, multi-instance last-wins,
ownership-checked cleanup); tool calls are audited to `mcp_audit.jsonl`; the
UI has an **MCP** button / Help › About dialog with harness detection,
Install & connect / Disconnect for Claude Code, Claude Desktop, Cursor, Codex,
OpenCode, hermes-agent, and pi, plus manual snippets and `forlite-mcp
print-config`. Plus **M11 complete** — `Artifacts > Deleted` list (reads `node.deleted=1`,
text/source filter, preview, context menu), `Timeline > List | Cluster` SVG
Event Cluster swimlane chart (one lane per top-level folder over time, hover
tooltip, cell drill to filtered List), shortcut registry (`web/src/shortcuts.ts`) with
Ctrl+1..8 / Alt+1..x / ↑↓ / Enter / `/` / `?` / Esc / Ctrl+C / Ctrl+O / Ctrl+B / Ctrl+A,
and a **Help** tab (About | Shortcuts | Tools; version from `/api/state`
replaces the old `v1.0` hardcode); plus M11 native Rust forensic carving for
JPEG/PNG/PDF/ZIP with **Carved** rows/badge in Artifacts > Deleted, on-demand
metadata/image/PDF/text preview and optional export to a host folder; plus
M9 (case-first landing + case store, shell/workspace polish, file inspector
with lazy SHA-256/MD5 `hash_cache`, extra preview viewers, Overview dashboard,
preview inspector polish, SSE indexing progress bars, source removal with
confirmation, extension mismatch + encryption detection, configurable
interesting-file rules, Annotations tab (Tags | Notes), Email and browser Web
artifact lists/viewers, schema v6), M8 (Overview dashboard + preview polish),
M4 (native NTFS, FAT12/16/32, exFAT and qcow2 readers, UTF-16 text
extraction, signature carver), M3 (LUKS1/LUKS2 unlocked in memory,
cross-source CTF triage, Markdown/HTML/JSON reports), M2 (native
ext2/3/4/squashfs/cpio readers, LVM2, FTS5, timeline, tags), and M1/M0 (CLI,
native VDI/VMDK readers, local axum web server + React).

## M0–M12 numbers (measured on this machine, debug/release build)

| Operation | Result |
|---|---|
| Index ext4 60,054 entries (60k files) | **314 ms** — 191k entries/s (M0, TSK) |
| Index ext4 2,011 entries — native (M2) | **9 ms** — 223k entries/s (+ FTS 12 ms) |
| Index ext4 2,011 entries — via TSK (M1) | 12–20 ms |
| VDI 19 MB (1 GB virtual) containing ext4 → native index, **no raw cache** | **26 ms** total (index 9 ms + FTS 12 ms); previously 327 ms + cache |
| VMDK sparse 13 MB (1 GB virtual) containing ext4 → native index | **~26 ms** total, no cache |
| Index squashfs zstd 306 entries (303 files, multi-block + 280 files) | **5 ms** + FTS 9 ms |
| `cat` a file (open case + query + native read) | **~2 ms** per call, including process startup |
| FTS5 content search (`search`) | **13–15 ms** per call (± 2.6k text docs) |
| `timeline --limit 500` | **10 ms** per call |
| Scan 2 GB, 4 patterns, 12 threads | **373 ms** — 5.5 GB/s (memory-backed, /tmp tmpfs) |
| DB for 60k entries | 12 MB (≈100 MB for 500k entries) |
| Synthetic LUKS1/LUKS2 8 MB: `add` (locked / unlock+index+FTS) | **~8 ms** per CLI call |
| `cat` a file inside LUKS (open case + KDF + read) | **~9 ms** |
| CTF triage, 2×8 MB LUKS (16 MB volume bytes + flag) | **~170–200 ms** (quick **~9 ms**) |
| Markdown/HTML/JSON report, 2 LUKS sources (including full triage) | **~160–195 ms** (1.9–5 KB output) |
| LUKS2 Argon2id KDF, cryptsetup fixture (payload has no fs yet) | **~153 ms** |
| M4 integration tests (NTFS/FAT/exFAT/qcow2 synthetic fixtures + carver) | **~50 ms** total (5 tests) |
| M5–M7 integration tests (cases/export/inspector/archive/OOXML) | **~10 ms** total (8 tests) |
| M8–M9 integration tests (overview/rules/notes/email/web/forensics) | **~70 ms** total (11 tests) |
| M10–M11 integration tests (cluster/deleted/carved) | **~50 ms** total (3 tests) |
| Release binary `forlite` / `forlite-server` | 5.1 MB / 6.8 MB |

Extrapolation for 40–50 GB: ext4 index ≈ 3–10 seconds (I/O bound), raw scan
≈ 25–100 seconds on SSD (≈5 minutes on HDD). The numbers above are
memory-backed and are an upper bound; real disk bandwidth is the limiting
factor.

## What works

- **LUKS1 & LUKS2**: parse headers directly from a `View`; unlock keyslots
  with PBKDF2 (LUKS1/LUKS2) and Argon2i/Argon2id (LUKS2), AF-merge, AES-XTS
  (plain64/plain64be) and AES-CBC-ESSIV:sha256 ciphers, 512/4096 sectors.
  Volumes without a passphrase stay locked (`fs_type="luks"`); unlocking
  re-indexes their contents. Passphrases/master keys live **in memory only** —
  never written to the DB, logs, case file, or report. The server keeps keys
  per volume in memory and asks again after a server restart.
- **Formats**: raw/`.img`/`.dd` (native), **VDI** (dynamic/static, native),
  **VMDK** (monolithicSparse uncompressed, multi-extent FLAT/SPARSE/ZERO
  descriptors, native), **qcow2** v2/v3 standard + zero clusters (native),
  E01/VHDX (via Sleuth Kit for indexing); compressed qcow2 clusters, backing
  files, encryption and extended L2 fall back to Sleuth Kit
- **Partitions**: MBR + GPT, including multiple partitions per image
- **LVM2** (single PV): VG metadata is parsed in Rust; each logical volume
  becomes its own volume (linear/striped extents on one PV map to `View`
  segments)
- **Native filesystems**: ext2/3/4 (extent tree, indirect blocks, fast
  symlinks, deleted files from slack dirents), **squashfs 4.0** (gzip/zlib,
  xz, lz4, zstd; basic/extended inodes, fragments, id table, symlinks),
  **cpio newc** (raw or gzip/xz/zstd compressed — initramfs), **NTFS** (MFT,
  update-sequence fixups, resident/non-resident `$DATA` data runs, sparse
  runs, deleted records via the in-use flag, Alternate Data Streams as
  `file:stream` nodes, volume label), **FAT12/16/32** (LFN, subdirectories,
  deleted entries, NTRes lowercase flags, volume label), **exFAT** (FAT and
  contiguous chains, file/stream/name entry sets, deleted entries, volume
  label). XFS/Btrfs are detected only.
- **Case**: one SQLite file in WAL mode per case, multiple sources per case;
  global search covers all sources in the case. The UI never shows the case
  DB path. Saved cases live in `${XDG_DATA_HOME:-$HOME/.local/share}/forlite/cases/`
  (`<id>.db`, override with `--cases-dir`/`FORLITE_CASES_DIR`); the landing
  page lists/creates/opens/deletes them, and `--case PATH` still opens one
  specific DB directly.
- **Indexer**: one transaction for the whole listing; ext4/squashfs/cpio/
  NTFS/FAT/exFAT use the native readers (including deleted files, no raw
  cache); TSK is only a fallback for unsupported structures
- **FTS5 file content**: on `add`, text files (`size <= 8 MB`, first 256 KB,
  no NUL, ≥90% printable) are extracted into the `node_fts` table; UTF-16
  LE/BE (BOM or NUL interleaving) is decoded to UTF-8 first; phrase/AND
  search is safe and returns highlighted snippets across sources/volumes
- **Timeline**: files ordered by mtime across sources, time-range filter
  (unix epoch or `YYYY-MM-DD [HH:MM:SS]` UTC), deleted files, directories
- **Tags**: per-file evidence labels (UNIQUE per node+label), filterable by
  label; shown under **Annotations > Tags**
- **Read file**: native for ext4/squashfs/cpio/NTFS/FAT/exFAT, including
  files inside VDI/VMDK/qcow2/LVM/LUKS; VDI/VMDK/qcow2 with supported
  filesystems create **no raw cache at all**
- **Carver** (`forlite carve <image> --out dir`): streaming signature scan
  for JPEG, PNG, PDF, and ZIP files (`PK\x03\x04` .. EOCD with comment
  length), with per-file size, file-count, and total-byte limits; writes
  `NNNNN_kind_offset.ext` files and reports source offsets. The same native
  scanner also powers **Artifacts > Deleted > Carved** in the UI (M11).
- **Deleted artifacts (M10)** — `GET /api/artifacts/deleted` lists
  `node.deleted=1` files (mtime desc, text/path filter, optional source,
  limit); UI sub-tab **Artifacts > Deleted** shows an input filter, source
  selector, table, click-to-preview, and context menu (Copy, Select all,
  See in Main). No recovery.
- **Timeline Event Cluster (M10)** — `GET /api/timeline/cluster` returns
  active time buckets plus swimlanes (one per top-level folder, max 24 with
  the rest merged into Other) and allocated/deleted counts per time cell;
  **Timeline > Cluster** renders an inline SVG swimlane timeline with hover
  tooltip and click-to-drill into List filtered to that cell's range.
  Histograms stay in Overview only. The **Timeline > List** view is unchanged.
  **Up/Down** moves the selection in Main, Timeline List, Artifacts,
  Annotations, and Triage; files open in the right preview pane, and Enter
  expands/collapses a folder in the Main tree.
- **Forensic carving in UI (M11)** — native Rust `forcore::carve::scan` scans
  readable volumes through `View` for JPEG/PNG/PDF/ZIP end markers (no
  PhotoRec/external binary); `Artifacts > Deleted` shows a secondary
  **Carved** section with a `carved` badge, offset/size/volume rows, a
  `Carve` button with loading/empty/error states, and a right-panel
  `CarvedPreview` that reads bytes on demand (`/api/artifacts/carved/info` and
  `/raw`) to show metadata plus Image/PDF/text/hex preview without writing
  temp files; optional **Export…** copies one carved file to a chosen host
  folder after confirmation. Evidence stays read-only.
- **Help & shortcuts (M10)** — **Help** tab (8th top nav item) with
  **About | Shortcuts | Tools**: About explains forlite and shows the version
  from `/api/state` (`CARGO_PKG_VERSION`, also used in the topbar brand),
  Shortcuts renders the `web/src/shortcuts.ts` registry in grouped keycap
  tables with platform/context notes, and Tools is a factual catalog per
  tab/sub-tab. Help content is English and offline (no network assets/links).
  Global shortcuts: Ctrl+1..8 top tabs, Alt+1..x active sub-tabs, `/` focus
  search, `?` Help > Shortcuts, Esc close top overlay/menu/dialog, Ctrl+O add
  source (shows sidebar + Browse), Ctrl+B toggle sidebar, Ctrl+C scoped copy,
  Ctrl+A scoped select all.
- **MCP bridge (M12)** — `forlite-mcp` (crates/formcp) speaks MCP over stdio
  and talks to the local `forserver` through `127.0.0.1` with the session
  token in the `x-forlite-token` header only (never in query strings or audit
  logs). Tools: `case_state`, `get_overview`, `list_tree`, `search`,
  `read_file`, `timeline`, `run_triage`, `triage_findings`, `grep_raw`,
  `list_artifacts`, `list_annotations`, `add_tag`, `add_note`; resources:
  `forlite://case/summary`, `forlite://case/triage/latest`,
  `forlite://case/notes`; prompts: `triage_case`, `timeline_summary`,
  `artifact_review`. List results use the compact envelope `{items, returned,
  truncated, next_cursor?}` (base64url offset cursor) with clamped limits;
  evidence stays read-only. `forserver` writes `~/.forlite/active.json`
  (override `--state-file` / `FORLITE_STATE_FILE`) on case open and removes it
  on close only when pid+port+token still match; `forlite-mcp` re-reads the
  file on every call, so switching or closing the case fails cleanly with
  `NO_ACTIVE_CASE`/`STALE_STATE` instead of falling back. The UI **MCP**
  dialog shows status, detects harnesses, and merges/removes only the
  `forlite` entry with backup + atomic writes (idempotent), plus copy-ready
  JSON/TOML/YAML snippets (also `forlite-mcp print-config`).
- **Name search**: substring match on paths, across sources in one case
- **Raw grep**: Aho-Corasick + parallel pread, no external process, safe
  across chunk boundaries
- **CTF triage** (across sources, including inside unlocked VDI/VMDK/qcow2/LVM/LUKS):
  flags in file contents (≤8 MB, native readers for NTFS/FAT/exFAT too), file
  names, and raw logical volume byte
  scan (4 MB chunks + 256 B overlap; detects `flag{`, `CTF{`, `HTB{`,
  `picoCTF{`, etc.), suspicious name list (`flag`, `password`, `secret`,
  archives, etc.) and deleted files; locked LUKS volumes are skipped with a
  note; `quick` mode skips the raw volume byte scan
- **Forensic signals (M9)** — extension/content mismatch detector (magic
  type vs filename extension with ambiguity whitelist), lightweight
  encryption detection (encrypted ZIP entries, PDF `/Encrypt`, OLE Office
  `EncryptedPackage`, VeraCrypt/TrueCrypt header), and interesting-file
  rules (built-in defaults + per-case custom rules editable in Triage's
  **Rules…** modal, optionally extended by a JSON file in `FORLITE_RULES`);
  findings appear in Triage, Overview, and the report
- **Case report**: Markdown, standalone HTML (inline CSS, escaped), or JSON —
  source/volume summary, stats, LUKS status, tags, analyst notes, timeline
  range, and triage results including mismatch, encrypted and interesting
  files (English headings/labels; JSON keys unchanged)
- **Overview dashboard (M8, redesigned)** — `/api/overview` aggregates the
  case with SQL `GROUP BY` queries (cached in memory and invalidated on
  source/tag/unlock/triage/note/rules/remove changes): 6 KPI tiles
  (sources, volumes, entries, files, deleted, size), a full-width
  activity-timeline hero chart (only populated hour/day/week buckets aligned
  to the first mtime, idle gaps skipped/merged, last bucket stops at the
  last activity, stacked allocated vs deleted with changing actual date/hour
  labels; `/api/overview?source_id=` can scope every stat to one source or
  combine all). Below it: a compact **File types** donut card (donut only;
  a window-icon button opens a modal with the full-size chart, complete
  extension legend and an explanation), a **Per volume** vertical histogram
  (timeline-style stacked bars for allocated vs deleted, files/size per
  volume), largest/recently-modified files, tags and analyst-note cards, and
  triage summary pills; conditional indexing/locked/error banners replace
  dedicated cards. A gear button above the KPI row (top-right) opens a
  downward overlay with **All sources** / single-source choices and
  OK/Cancel (outside click or Escape cancels; OK reloads every overview stat
  via `source_id`). File types, Per volume and Largest files share the same
  card height; the donut and histogram stretch to fill it. Charts use a bright varied
  semantic palette (CSS variables) rather than blue bars. Clicking items
  opens the preview or jumps to the related tab; empty states are explicit.
- **Indexing progress** — adding/indexing evidence (Landing "Create case"
  or workspace "Add & index") streams SSE `source` `progress` events and
  shows a stage label + percentage progress bar; creating a case with a
  path and adding a source both emit `starting` → `progress` → `ready`/`error`.
- **Remove evidence source** — each source in the workspace SOURCES sidebar
  has a remove button guarded by a custom confirmation modal. Removing a
  source deletes only its case data (source/volume/node rows, tags, notes,
  hash/artifact caches, FTS rows, and source work cache under the case
  `.cache` dir); the original evidence file on disk is never touched.
- **Preview inspector polish (M8)** — tag chips plus inline add-tag input in
  the preview header, compact 3-column grouped metadata (identity/type,
  times, full-width hashes), and a draggable horizontal splitter between
  metadata and tabs/body (pointer + keyboard, double-click reset, persisted
  `forlite.metaHeight`, clamped on resize)
- **Artifacts (M9)** — **Email** list parses EML messages and iterates MBOX
  files natively (Date, From, To, Subject, attachments, source/path); clicking
  a row opens the preview with an **Email** tab showing headers/body/
  attachment list. **Web** extracts Chrome/Chromium and Firefox
  History/Downloads/Bookmarks/Search from SQLite/JSON files, reading DBs
  through a throwaway temp copy including `-wal`/`-shm` sidecars (evidence
  never opened directly or written); unknown schemas are skipped with notes.
  Results are cached per case signature in `artifact_cache`
- **Annotations (Tags | Notes) (M9)** — the **Annotations** tab has two
  sub-tabs: **Tags** (per-file labels, context menu, See in Main) and
  **Notes** (cross-file analyst note list ordered by update time with `?q=`
  search, row click to preview, delete, and the case-note editor). Per-node
  notes (schema v6 `note` table, cascade-deleted with nodes) are
  edited/deleted in the preview inspector. The case note is stored in
  `meta.case_note` via `/api/case-note`. No duplicate sidebar notes dock.
- **Case shell (M5)** — landing page with **Open case** / **New case** (title +
  optional evidence path + Browse), resume banner, delete case without
  touching evidence, and Close case back to landing; server can run with no
  active case. Case endpoints: `/api/cases` (GET/POST),
  `/api/cases/{id}/open`, `/api/cases/{id}/close`, `DELETE /api/cases/{id}`;
  other case endpoints return a clear `no case is open` error when idle.
- **Inspector (M6)** — `/api/fileinfo` returns full node metadata
  (created/accessed/modified/changed times, mode, uid/gid, inode, status,
  size) plus detected file type, MIME, category and viewer kind;
  `/api/hash` computes SHA-256 + MD5 lazily in one streaming pass through the
  `View` and caches results in `hash_cache` (cascade-deleted with
  nodes). No NSRL. The right panel groups identity/type, times and hashes
  (copy buttons, on-demand compute for big files). `/api/metadata` parses
  PNG chunks, EXIF JPEG/TIFF, PDF info, OOXML core/app properties natively
  and optionally enriches with system `exiftool` when installed.
- **Preview viewers (M7)** — tabs Text | Hex | Metadata | Strings plus
  contextual Image | Archive | Document tabs. Strings extracts printable
  ASCII and UTF-16LE/BE with offset, encoding, min length, count/byte limits
  and filtering. Image streams via `/api/raw` with `Content-Type` and Range
  support (PNG/JPEG/GIF/WebP/BMP/TIFF as supported by the browser, SVG via
  `<img>` only) with fit/100% zoom. Archive lists and previews entries from
  zip (stored/deflate), tar, tar.gz/tgz, tar.xz/txz, tar.zst/tzst, gzip, xz
  and zstd single members with size/entry/extraction guards; 7z, RAR and
  encrypted zip give clear unsupported messages. Document shows PDF via the
  browser's embedded viewer and OOXML docx (paragraphs + image list), xlsx
  (sheet tabs + read-only table) and pptx (per-slide text); legacy
  `.doc/.xls/.ppt` are rejected with a clear note. SQLite viewer is
  intentionally not included.
- **Export / download (M5)** — context menu on the Main tree offers Download
  file / Download folder, picking a writable host folder through the
  interactive Browse dialog (with New folder), confirming overwrite,
  validating path components, and streaming progress over SSE.
- **Web UI** (`forlite-server`): light, calm workbench with a two-row topbar
  (`Forlite · case · v<version>` from `/api/state`, text nav `Main | Overview |
  Timeline | Artifacts | Annotations | Triage | Report | Help` and search bar
  with radio `File | Content | All`
  default `File` plus a secondary **Raw scan** action), hideable Data Sources
  sidebar via a `>`/`<` edge handle (`Ctrl/Cmd+B`, persisted), path input +
  Browse dialog (file/folder, filter, hidden, quick locations, New folder),
  volume tree starting fully collapsed with Name/Size/Modified columns
  (expand/collapse all, virtualized rows, auto-reveal from search/timeline/
  tags/triage), persistent preview pane with draggable/keyboard-resizable
  divider (persisted width, min widths 460/300, double-click reset), metadata/
  viewer splitter, custom right-click menu (Copy, scoped Select all, See in
  Main, Download), interactive report from JSON, full Overview dashboard,
  Timeline (List | Cluster), Artifacts (Email/Web/Deleted + Carved),
  Annotations (Tags/Notes), Help (About/Shortcuts/Tools), CTF Triage with
  Rules modal, raw scan flat table, LUKS unlock form + passphrase on add,
  SSE auto-refresh, indexing progress bars (Landing + workspace), sidebar
  source removal with a custom confirm modal, and the SPA embedded in the
  server binary. All UI copy is English.

### Native reader notes

VDI, VMDK, and qcow2 are read directly by Rust (`vdi.rs`, `vmdk.rs`,
`qcow2.rs`, tested against `qemu-img`/`mkfs` fixtures). All native filesystem
readers (ext4, squashfs, cpio, NTFS, FAT, exFAT) read through the `View`
abstraction (a linear window over an `Image`, an LVM segment map, or a LUKS
decrypted view), so formats/containers share the same path without converting
the whole image. The sparse raw cache (`.case.cache/`) is only created for
non-raw sources that need `fls`/`icat` as a TSK fallback (e.g. compressed
NTFS `$DATA`, unsupported qcow2 features, E01/VHDX).

Not yet supported by native readers: E01, VHDX, compressed/streamOptimized
VMDK, chained snapshots, compressed qcow2 clusters/backing files, multi-PV
LVM, thin pools/snapshots/RAID LVM, compressed/encrypted NTFS `$DATA`, and
NTFS `$UsnJrnl`/`$LogFile` parsing. 7z/RAR/encrypted-archive viewers,
legacy `.doc/.xls/.ppt` parsing, and deep polyglot magic detection are also
still open.

## Usage

### Quick start (`./run.sh`)

```bash
./run.sh                  # check/install deps, update, build if needed, start server at the landing page
./run.sh --port 8790 --no-open
./run.sh --cases-dir /tmp/forlite-cases  # custom saved-cases directory
./run.sh --case /tmp/case.db --no-open   # open one DB directly (legacy flow)
./run.sh --status         # check the running server
./run.sh --stop           # stop the server from the pidfile
```

Default cases directory: `${XDG_DATA_HOME:-$HOME/.local/share}/forlite/cases`
(override with `--cases-dir DIR` or `FORLITE_CASES_DIR`). Without `--case`
the server starts at the Open/New case landing page; `--case PATH` or
`FORLITE_CASE` keeps the old direct-open behavior.

`run.sh` automatically:
1. checks and installs missing tools (Rust via rustup when `cargo` is absent,
   Node.js 18+/npm via apt when missing, base tools, and optional Sleuth Kit
   for E01/NTFS/FAT fallback);
2. runs `git fetch`/`git pull --ff-only` when upstream has newer commits and
   the working tree is clean (`--no-update` to skip);
3. reinstalls npm dependencies when `package.json`/lockfile changed, rebuilds
   `web/dist` when frontend sources changed, and rebuilds the release binaries
   when Rust sources / `web/dist` changed (`--rebuild` to force);
4. starts `forlite-server` in the background (or `--foreground`/`-f`), waits
   for the `/api/cases` health check, then prints a banner with RUNNING
   status, local URL + token, case/cases-dir, PID, log path, how to follow
   the log, and how to stop the server.

Server logs go to `logs/forlite.log` (change with `FORLITE_LOG_DIR`/
`FORLITE_LOG_FILE`); pid/URL go to `logs/forlite.pid` and `logs/forlite.url`.
`FORLITE_PORT`, `FORLITE_CASES_DIR`, `FORLITE_CASE`, and `FORLITE_TOKEN` are
also read from the environment.

### CLI

```bash
cargo build --release
BIN=./target/release/forlite
export FORLITE_CASE=/tmp/case.db     # or --case <path>

$BIN add disk.ext4                    # add source + index + FTS5 text index
$BIN add disk.vdi                     # VDI dynamic/static, native reader
$BIN add disk.vmdk                    # VMDK sparse / descriptor
$BIN add root.sqfs                    # squashfs (gzip/xz/lz4/zstd)
$BIN add initramfs.cpio.gz            # cpio newc raw/gzip/xz/zstd
$BIN add lvm.img                      # LVM2 single-PV: each LV becomes a volume
$BIN add luks.img                     # locked (no passphrase given)
$BIN --passphrase '...' add luks.img  # unlock + index immediately (or FORLITE_PASSPHRASE)
$BIN --passphrase '...' unlock --volume 2   # unlock a locked LUKS volume
$BIN --passphrase '...' cat --source 3 /flag.txt   # read a file inside LUKS
$BIN info                             # case summary (including LUKS status)
$BIN ls --path /root                  # list a directory
$BIN ls --path /etc --deleted         # deleted files only
$BIN cat /root/flag.txt               # print file contents (native, no icat)
$BIN find flag                        # search names/paths
$BIN search flag                      # search text content (FTS5, all sources)
$BIN search nested --source 2         # limit to one source
$BIN timeline --from "2026-12-18" --to "2026-12-19" --deleted --dirs
$BIN timeline --limit 500
$BIN tag /root/flag.txt evidence      # add a tag
$BIN tag /root/flag.txt evidence --remove
$BIN tags                             # list all tags
$BIN tags evidence                    # tags with a specific label
$BIN grep --ctf                       # scan the whole image: flag{, CTF{, HTB{...
$BIN grep "password" --max 20         # any literal pattern
$BIN carve disk.img --out /tmp/carved # carve jpg/png/pdf/zip by signature
$BIN --passphrase '...' triage         # CTF triage across all sources
$BIN --passphrase '...' triage --quick # skip raw volume byte scan (fast)
$BIN triage --source 2 --json         # triage one source, JSON output
$BIN --passphrase '...' report --format html --out report.html
$BIN --passphrase '...' report --format md --quick
$BIN --passphrase '...' report --format json --source 2
$BIN add image2.vmdk                  # second source in the same case
```

### Web UI (localhost)

```bash
# once: build the frontend (requires Node 20+)
cd web && npm install && npm run build && cd ..

cargo build --release
./target/release/forlite-server --cases-dir /tmp/forlite-cases
# -> open http://127.0.0.1:8765/?token=<random> (landing: Open/New case)
./target/release/forlite-server --case /tmp/case.db   # direct-open legacy flow
```

- Binds to `127.0.0.1` only. Every `/api/*` call requires the session token
  (`x-forlite-token` header or `?token=` for EventSource, and `?token=` for
  `/api/raw` image/PDF iframe URLs), so other web pages in the browser cannot
  read evidence via localhost.
- `--no-open` to skip opening the browser, `--port`, `--token`, `--case` (or
  `FORLITE_CASE`), `--cases-dir` (or `FORLITE_CASES_DIR`, default
  `~/.local/share/forlite/cases`).
- The frontend builds into `web/dist` and is **embedded into the
  `forlite-server` binary** by `build.rs`; the server can run from any
  directory. If `web/dist` is absent at `cargo build` time, the server embeds
  a placeholder page.
- Endpoints: `/api/cases` (GET list/POST create), `/api/cases/{id}/open`,
  `/api/cases/{id}/close`, `DELETE /api/cases/{id}`; `/api/state` (including
  `version` and LUKS metadata/status + `key_in_memory`), `/api/sources` (POST, optional
  `passphrase`, SSE progress), `DELETE /api/sources/{id}` (remove source from
  case only), `/api/unlock` (POST `{volume_id, passphrase}`), `/api/dir`,
  `/api/tree` (all nodes of one volume for the tree UI), `/api/browse`
  (local filesystem path dialog with `writable`), `/api/mkdir` (new folder),
  `/api/content`, `/api/fileinfo`, `/api/hash`, `/api/metadata`,
  `/api/strings`, `/api/raw` (Range, Content-Type, `download`), `/api/rawslice`,
  `/api/archive`, `/api/archive/entry`, `/api/document`, `/api/export` (POST,
  SSE progress), `/api/search`, `/api/search-content`, `/api/timeline`,
  `/api/tags` (GET/POST), `/api/tags/{id}` (DELETE), `/api/grep` (POST),
  `/api/triage` (POST `{source_id?, quick?}`), `/api/report` (GET
  `?format=md|html|json&quick=&source_id=`), `/api/overview` (optional
  `?source_id=`), `/api/notes`
  (GET `?node_id=&q=` / POST add-or-update), `/api/notes/{id}` (DELETE),
  `/api/rules` (GET/PUT custom interesting-file rules), `/api/case-note`
  (GET/PUT), `/api/artifacts/email`, `/api/artifacts/email/messages`,
  `/api/artifacts/web`, `/api/artifacts/deleted` (`?q=&source_id=&limit=`),
  `/api/artifacts/carved` (POST scan), `/api/artifacts/carved/info`,
  `/api/artifacts/carved/raw`, `/api/artifacts/carved/export` (POST),
  `/api/timeline/cluster` (`?source_id=&from=&to=&bucket_secs=`),
  `/api/events` (SSE).
- UI tips: choose the search mode with the radio **File | Content | All**
  (default File) and press Enter; **Raw scan** next to it scans raw volume
  bytes. Use **Main**, **Overview**, **Timeline** (List | Cluster),
  **Artifacts** (Email | Web | Deleted), **Annotations** (Tags | Notes),
  **Triage**, **Report**, and **Help** (About | Shortcuts | Tools) in the
  second topbar row; **Close case** is in the sidebar footer. Keyboard
  shortcuts: Ctrl+1..8 top tabs, Alt+1..x active sub-tabs, `/` focus search,
  `?` Help > Shortcuts, Esc close top overlay/menu/dialog, Ctrl+O add source,
  Ctrl+B toggle sidebar, Ctrl+C scoped copy, Ctrl+A scoped select all (see
  Help > Shortcuts for the full registry table). In Deleted, **Carve** scans
  readable volumes and shows the Carved section; click a carved row to preview
  and use **Export…** to copy it to a host folder. Overview cards/lists
  jump to tabs (including Annotations > Tags/Notes) or open the preview; edit
  notes and add tags in the preview panel, and edit the case note in
  Annotations > Notes; **Rules…** in the Triage toolbar edits custom interesting-
  file rules; Email/Web lists in Artifacts open node previews (Email tab for
  EML/MBOX files). Clicking search/timeline/tags/triage/report/raw-scan
  results opens the right preview without changing the left panel;
  right-click gives Copy/Select all scoped to that section, and **See in
  Main** where applicable; in Main, file/folder rows offer **Download file** /
  **Download folder** with a host-folder chooser. Locked LUKS volumes show a
  passphrase box for **Unlock & index**; a passphrase can also be entered in
  the **Add Data Source** form; the report can be previewed interactively
  and downloaded (Markdown/HTML/JSON); the preview pane closes with `×` and
  reopens when a file is selected; drag the preview divider, resize the
  metadata splitter, or use arrow keys to resize them.
- Frontend dev mode: `npm run dev` (port 5173, proxies `/api` to 8765).

### Test fixtures

```bash
python3 scripts/mkfixture.py disk.ext4 /tmp/parts   # builds mbr_disk.img + gpt_disk.img
qemu-img convert -O vdi disk.ext4 disk.vdi          # VDI fixture
qemu-img convert -O vmdk -o subformat=monolithicSparse disk.ext4 disk.vmdk
mksquashfs src tree.sqfs -comp zstd                  # squashfs fixture
(cd src && find . | cpio -o -H newc | gzip) > initramfs.cpio.gz
# test native readers + M2 (ext4/squashfs/cpio/LVM/FTS/timeline/tag):
cargo test --release
```

The M2 tests (`crates/forcore/tests/m2_native.rs`) build their own fixtures
with `mkfs.ext4`, `debugfs`, `mksquashfs`, `cpio`, and a synthetic LVM2 image;
if a system tool is missing, the test is skipped. The M4 tests
(`crates/forcore/tests/m4_native.rs`) build synthetic NTFS and exFAT images in
pure Rust (files, deleted entries, ADS, non-resident data, labels), plus FAT
via `mkfs.fat`+mtools and qcow2+ext4 via `qemu-img`+`mkfs.ext4` (skipped when
the tool is missing), and test carving and UTF-16 extraction. The M3 tests
(`crates/forcore/tests/m3.rs`) build synthetic LUKS1/LUKS2 fixtures in pure
Rust (small-iteration PBKDF2 + encrypted ext4 payload) and test
unlock/index/FTS/reading deleted files, that no passphrase is stored in the
DB/WAL, cross-source triage, and md/html/json reports. The M5–M7 tests
(`crates/forcore/tests/m5_m6_m7.rs`) cover the case registry, export
file/folder/overwrite/path-traversal, type/MIME, PNG/JPEG/PDF/OOXML metadata,
MD5/SHA-256 + `hash_cache`, strings, zip/tar/gz/xz/zstd/tar.gz archives with
extraction guards, OOXML/legacy documents, and the M8/M9 modules
(`crates/forcore/tests/m9.rs`, 11 tests): Overview/triage/forensics counts,
extension mismatch + encryption detection + interesting rules, analyst notes
CRUD/search/cascade + artifact cache, EML/MBOX parsing and case scan, Chrome/
Firefox SQLite/JSON parsing and case scan on a synthetic exFAT image, WAL
sidecar recovery from a temp copy, remove-source cascading cleanup (FTS,
tags, notes, artifact cache; other sources + evidence file intact),
activity-bucket histogram alignment/skipping/stops-at-last-activity, and
single-source overview scoping (counts, timeline, extensions, lists, tags,
notes). The M10–M11 tests (`crates/forcore/tests/m10.rs`, 2 tests;
`crates/forcore/tests/m11.rs`, 1 test) cover cluster buckets/source/range/
>72-bucket merge, deleted-file filtering/limits, and carve scan/extract/
export/overwrite/truncation on a synthetic exFAT fixture with JPEG/PNG/PDF/
ZIP while confirming evidence bytes are unchanged. The UI (Overview,
Annotations, Rules modal, Artifacts lists, splitter/tag chips, plus M10/M11
Help, Timeline Cluster, Deleted/Carved preview) is verified via `tsc`/Vite
build and endpoint smoke tests; no headless-browser test is checked into the
repo (M10/M11 were additionally checked with headless Chrome/CDP in /tmp).

The M12 tests cover both sides: `crates/forserver/src/mcp_api.rs` unit tests
drive the real axum router against a synthetic exFAT case (header-only 401 auth,
`NO_ACTIVE_CASE`, paging/`next_cursor`/invalid cursors, limit clamps,
`read_file` 16 KB/64 KB/512 B/4 KB/strings 200/email errors, `NO_TRIAGE`,
`run_triage` top clamp, `grep_raw` pattern/time/context clamps, annotations,
artifact envelopes, `active.json` 0700/0600 + multi-instance ownership, and
unchanged evidence bytes). `crates/formcp/tests/stdio.rs` runs the real
`forlite-mcp` binary over stdio against mock loopback servers (initialize,
13 tools + annotations, resources, prompts, state switch to another server,
missing/dead-pid/invalid state and closed case, one-text JSON results without
`structuredContent`, audit JSONL without the token, unknown/extra argument
rejection, `print-config`, and harness merge/backup/idempotent/disconnect in a
temp HOME).

## Layout

```
crates/forcore/   image, vdi, vmdk, qcow2, cache, partition (MBR/GPT), fsprobe,
                  view (linear window + decryption), ext4, squashfs, cpio,
                  ntfs, fat, exfat, compress, carve, cluster, lvm, luks,
                  textindex (FTS5 + UTF-16), triage, report, cases, inspect,
                  archive, document, overview, forensics, email, web, db
                  (SQLite schema v6), index, ops, scan (Aho-Corasick)
crates/forcli/    binary `forlite` (CLI)
crates/forserver/ binary `forlite-server` (axum API + embedded SPA; M12 `mcp_api.rs`)
crates/formcp/    binary `forlite-mcp` (MCP stdio bridge: tools/resources/prompts,
                  active-state client, audit JSONL, harness install/detect)
web/              React + Vite + TypeScript SPA (light theme; shortcuts.ts,
                  Help.tsx)
scripts/          fixture generator
```

Roadmap: M8 (Overview dashboard + preview inspector polish), M9
(lightweight forensic modules: mismatch/encryption/rules, analyst notes,
email/web artifacts), M10 (Deleted artifacts, Timeline Cluster, shortcuts,
Help tab), M11 (native forensic carving UI), and M12 (local MCP server for AI
agents + harness setup UI) are complete. Next is M13 — Tauri desktop app and
M14 — desktop features & shortcuts; backlog (format/forensik & ide tambahan)
terpisah di luar milestone; see `PLAN.md`.
