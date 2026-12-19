# Forlite Frontend Redesign — Implementation Brief

Status: **ready to implement**
Scope: frontend redesign + English UI copy + small launcher/docs alignment
Base commit: `af5ee4a` (working tree clean at time of writing)

---

## 1. Goals and non-negotiables

Forlite is a lightweight Autopsy legacy remake: Rust backend, browser UI on
`127.0.0.1`, SQLite WAL + FTS5, no JVM/Solr, evidence read-only, instant
browsing. The frontend currently works but feels too dark/cyberpunk for long
sessions. Redesign it into a calm, light, minimalist desktop-like workbench.

Must keep:

- Rust backend behavior and APIs intact: `add`, indexing, FTS5 search,
  timeline, tags, grep, LUKS unlock, triage, report, browse, tree, events.
- Evidence remains read-only. Passphrases/master keys never go to DB, logs,
  case files, or browser localStorage.
- Server remains bound to `127.0.0.1`; every `/api/*` call keeps token auth.
- No JVM, no Solr, no heavy UI framework, no external CDN/font fetch (must
  remain offline and low RAM).
- Existing `run.sh` auto-install/update/build/start + banner behavior stays,
  except case DB default path and English copy as noted below.
- The user's earlier evaluation notes are **kept for later** and must not be
  executed as part of this UI redesign.

---

## 2. Design direction (from `ui-ux-pro-max`)

Verified search result with the skill:

- Style: **Minimalism & Swiss Style** (flat, clean, functional, high contrast,
  professional tooling).
- Dials: variance **2/10** (minimal/centered), motion **2/10** (subtle),
  density **8/10** (dense dashboard/tool).
- Color reference: neutral light surfaces + restrained blue accent + small
  amber/red semantic accents.
- Typography reference: technical dashboard sans + mono (`Fira Sans`/`Fira
  Code` or `Inter` were suggested, but use local system stacks to avoid
  network requests and bundle bloat).

Avoid explicitly:

- Gradients, neon/glow, glassmorphism, neumorphism, heavy shadows, large
  radii, cyberpunk styling, emoji as icons.
- Full-blue surfaces everywhere; blue is an accent, not the canvas.
- Gray-on-gray low contrast micro text.
- Excessive animation; respect `prefers-reduced-motion`.
- A fixed empty preview that wastes 40% width while browsing Timeline.

Visual feel: VS Code Light+ / macOS Finder list view / modern Swiss
workbench — quiet, flat, readable for hours.

---

## 3. Color system

User-approved base palette:

- Background / canvas: `#F5F6F8` (60%)
- Chrome / panels: `#E7EBF0` (30%)
- Primary accent: `#2563EB` (10%)

Recommended refined tokens (use CSS custom properties in `web/src/styles.css`
`:root`; no raw hex in component rules):

| Token | Value | Role |
|---|---|---|
| `--bg` | `#F5F6F8` | main canvas: tree/timeline/search background |
| `--chrome` | `#E7EBF0` | sidebar, topbar, toolbars, table headers, modal header/footer |
| `--chrome-2` | `#DDE3EB` | hover/pressed on chrome, secondary buttons |
| `--surface` | `#FFFFFF` | preview reading area, inputs, modal body, elevated cards |
| `--line` | `#CFD7E1` | visible hairlines / dividers / input borders |
| `--line-soft` | `#E1E6EE` | row separators |
| `--text` | `#1F2937` | primary text (13.6:1 on `--bg`) |
| `--muted` | `#5B6472` | secondary/micro text (5.5:1 on `--bg`, 5.0:1 on `--chrome`) |
| `--text-strong` | `#111827` | headings/selected names if needed |
| `--accent` | `#2563EB` | primary buttons, focus ring, active tab indicator |
| `--accent-hover` | `#1D4ED8` | hover/active accent; also accessible link text on `--bg` (6.2:1) |
| `--accent-soft` | `#E8F0FE` | selected tree/table row tint, active nav soft state |
| `--accent-border` | `#AFC8F5` | border on selected/tinted elements |
| `--folder` | `#B45309` | folder icon (amber, darkened for light contrast) |
| `--green` | `#15803D` | success / flag values |
| `--red` | `#B91C1C` | deleted / destructive / error (use this instead of `#DC2626` for small text) |
| `--red-soft` | `#FDECEC` | deleted badge/toast background |
| `--focus` | `#2563EB` | focus ring; use `outline: 2px solid var(--accent)` / `box-shadow: 0 0 0 3px rgba(37,99,235,.2)` |

Contrast check already done:

- `#1F2937` on `#F5F6F8` = 13.57:1; on `#E7EBF0` = 12.26:1.
- `#5B6472` on `#F5F6F8` = 5.53:1; on `#E7EBF0` = 5.00:1.
- `#FFFFFF` on `#2563EB` = 5.17:1.
- `#2563EB` on `#F5F6F8` = 4.78:1 (OK for accents/large; use `--accent-hover`
  for small link text).
- Do **not** use `#64748B` for micro text on `#F5F6F8` (4.4:1, fails AA).

Rules:

- No gradients anywhere.
- Borders: 1px `--line` / `--line-soft`; no heavy shadows. Modal may use one
  subtle large shadow for separation only.
- Radius: 4–6px for buttons/inputs/rows/cards; 8px for modal.
- Selection rows use `--accent-soft` + dark text + 2px left accent bar; solid
  blue only for primary CTA and focus.
- Hover shifts background/border only, ~120–160ms.
- Preview reading area is `--surface` white with dark text for long reading.
- Light theme is the default and only required theme for this pass; tokens
  should still be structured so dark can be added later if wanted.

---

## 4. Typography, icons, spacing

Fonts (no network import):

```css
--sans: system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", sans-serif;
--mono: ui-monospace, "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace;
```

Sizes:

- App body: `13px`, line-height `1.45`.
- Section headings/view titles: `14–15px`, weight 600.
- Micro metadata (size/date/mode/hex): `11.5px` mono, never below `11px`.
- Use `font-variant-numeric: tabular-nums` on sizes/timestamps/counts.
- Tree rows: `28px` height. Timeline rows: `30–32px` height. Buttons/inputs:
  `28–32px` height; compact toolbar buttons `24–26px`.

Icons:

- Keep inline SVG icons (folder/file, chevrons, search/timeline/etc as needed).
- Stroke-based, 14–16px, stroke width ~1.5–1.8.
- No emoji as icons. Current folder/file SVG paths can be reused with new
  colors (`--folder` for folder, `--muted`/slate for file).
- Give icon-only buttons `aria-label`/`title` and visible hover/focus.

Spacing:

- Compact but breathing: 8px grid, panel padding 10–12px, row padding 6–10px.
- Use monospace for paths/metadata; sans for labels/buttons.
- Sticky table/tree headers remain visible while scrolling.

---

## 5. Layout specification

Target shell:

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ ◈ Forlite   [◧]  [ Search file names / contents… ]  □ content  □ all         │
│                                        Timeline  Tags  Triage  Report  Grep  │
├────────────────────┬──────────────────────────────────────┬──────────────────┤
│ DATA SOURCES       │ 92 entries              [Expand all] [Collapse all]     │
│ [path input][Browse…]│ ┌ Name ─────────────── Size ── Modified ─────────────┐ │
│ [LUKS passphrase]  │ │ ▸ etc                   —   2026-12-19 19:23        │ │
│ [ Add & index ]    │ │ ▸ home                  —   2026-12-19 19:23        │ │
│ ────────────────── │ │ ▸ usr                   —   2026-12-19 19:23        │ │
│ SOURCES         1  │ │                                                    │ │
│ [ RAW ] demo.img   │ │                                                    │ │
│ ext · 47 entries   │ │                                                    │ │
│ (hideable sidebar) │ └────────────────────────────────────────────────────┘ │
│                    │          ← draggable divider →      │ Preview       [×] │
└────────────────────┴──────────────────────────────────────┴──────────────────┘
```

### 5.1 Top bar

- Slim height ~46px; background `--chrome`; bottom hairline `--line`.
- Left: brand mark + `Forlite` (no case DB path!).
- Toggle button for left sidebar near brand (label/tooltip
  `Hide sources` / `Show sources`, `aria-expanded`, keyboard shortcut
  `Ctrl/Cmd+B`, ignored while typing in inputs/textareas).
- Center: global search input + `content` checkbox (FTS5) + `all` checkbox.
  Keep current debounce/search behavior; placeholder changes to
  `Search file names…` / `Search file contents (FTS5)…`.
- Right: `Timeline`, `Tags`, `Triage`, `Report`, `Grep` buttons (same behavior
  as now). Active view uses soft accent background + accent border/underline,
  not saturated blue fill.
- Remove the old `.case-path` element showing `st?.case ?? ""` (currently
  `web/src/App.tsx` around line 549). Do not show any DB path in the UI.
- The old `.pathbar` can be removed or reduced to a slim content toolbar per
  view; avoid duplicate stacking of two heavy header rows. Tree toolbar,
  timeline result head, search result head, tags head etc. already provide
  contextual labels.

### 5.2 Left sidebar — Data Sources (hideable)

- Width ~260px (`flex: none`), background `--chrome`, right border `--line`.
- Top: `DATA SOURCES` section with:
  - path input + `Browse…` button (keep browse dialog),
  - LUKS passphrase input (`type=password`, placeholder
    `LUKS passphrase (optional)`),
  - primary button `Add & index` / `Indexing…`.
- Below: `SOURCES` header + count badge, scrollable source list. Each source
  card/button shows format badge, filename, fs label, entry count, locked /
  deleted indicators; active source uses accent left bar + soft accent tint.
- Sidebar can be hidden completely; state persisted in localStorage key
  `forlite.sidebarHidden` (`"1"` hidden, absent/`"0"` visible).
- When hidden, center area expands full width. Keep a clear way to reopen via
  the topbar toggle (do not trap the user).
- Footer line: e.g. `Forlite · local 127.0.0.1` (no `M3` label needed unless
  desired; no secrets).
- Ensure source list scrolls independently; Add panel stays on top.

### 5.3 Center — evidence tree

Default behavior change:

- **All directories start collapsed.** On tree load (and on source change /
  post-unlock refresh), initialize collapsed set to all directory IDs from
  `buildTree`. Only root-level entries are visible initially.
- Toolbar: `N entries`, `Expand all`, `Collapse all` (keep).
- Sticky column header: `Name` | `Size` | `Modified` on `--chrome` strip.
- Each row:
  - chevron for directories (invisible spacer for files),
  - folder/file icon,
  - indented name with ellipsis + `title` full path,
  - right-aligned `Size` column (files: `fmtSize`, dirs: `—`),
  - right-aligned `Modified` column formatted `YYYY-MM-DD HH:MM` from `mtime`
    (tooltip full local date/time; `—` if zero/unknown),
  - `deleted` badge when deleted; deleted row text muted/strikethrough but
    still readable.
- Fixed/minimum widths so micro text remains visible:
  - `Size` column ~76px,
  - `Modified` column ~136px,
  - `Name` flexes with `min-width: 140px`, ellipsis,
  - indent 16px per tree depth + subtle vertical guide lines optional,
  - row height 28px, virtualized exactly like current implementation (fixed
    row height + overscan + absolute positioning).
- Keep virtualized rendering and `FlatRow` flattening; update `TREE_ROW_H` to
  matching CSS (28px).
- Keep auto-reveal from Search/Timeline/Tags/Triage: `openEntry` sets
  `revealId`/`revealSeq`; TreeView must expand only ancestors of the target
  and scroll it to center. Do not reset other collapsed folders unless needed.
- Folder click toggles; file click selects/previews without navigating away.
- Keep handling for `$OrphanFiles` and root `/` exclusion from display, while
  preserving backend node data.

### 5.4 Right — preview pane and draggable divider

States:

- Preview pane is **hidden when no file is selected** (or after user closes
  it), so Timeline/search/tree browsing use full width.
- Selecting a file from tree/search/timeline/tags/triage opens the preview
  (`previewOpen = true`).
- Close button (`×`, aria-label `Close preview`) hides preview while keeping
  selection highlight if desired; next file selection reopens it.
- Preview pane structure (light):
  - header: icon + filename + full path + close button,
  - metadata grid: Size, Mode, Owner, Modified, Inode, Status,
  - tags row with chips + `+ tag (Enter)` input,
  - tabs `Text` / `Hex` + `preview truncated` note,
  - scrollable `--surface` body with readable mono text/hex colors.
- Preview reading area background `--surface`; borders/chrome use `--chrome`.

Draggable divider:

- Between center content and preview pane, a vertical splitter:
  - visible 1px hairline `--line`, wider invisible hit area ~6–8px,
  - cursor `col-resize`; subtle hover/focus accent grip,
  - pointer drag updates preview width in px in real time,
  - persisted in localStorage key `forlite.previewWidth`,
  - double-click resets to default width,
  - keyboard accessible: `role="separator"`, `aria-orientation="vertical"`,
    `tabIndex=0`, ArrowLeft/ArrowRight adjusts ±16px (Shift = larger step
    optional), `aria-valuenow/min/max` as appropriate, visible focus ring.
- Width constraints (must protect tree micro columns):
  - preview min width: `300px`,
  - center/tree min width: `460px` (enough for Name min 140 + Size 76 +
    Modified 136 + padding/indent),
  - divider ~6px,
  - default preview width: `clamp(340px, 36vw, 520px)`,
  - max preview width = `containerWidth - treeMin - dividerWidth`,
  - on window resize, clamp saved width; if container cannot satisfy both
    minimums (`container < treeMin + previewMin + divider`), prefer keeping
    tree readable and auto-collapse/overlay preview instead of squeezing
    columns. Do not let Modified/Size disappear.
- While dragging: disable text selection (`user-select: none` on body or
  dragging class), use pointer capture, clean up on pointerup/cancel.
- Divider only shown when preview is open.

### 5.5 Timeline

- Keep API `/api/timeline?limit=500`; full width when preview hidden.
- Table with fixed columns via colgroup/col styles (avoid old `nth-child`
  widths bug where time column took all space):
  - `Time` ~142–150px, `Name / Path` flexible, `Size` ~92px, `Source` ~68px.
- Row height ~30–32px, sticky header, readable path with ellipsis + tooltip,
  deleted badge, source `#id`. Header count/result head in muted text.
- Clicking a row opens the file in preview and auto-reveals it in tree (as
  currently).
- English copy: `Time`, `Name / Path`, `Size`, `Source`, `Loading timeline…`,
  `N events (newest modified first)`, empty-state message.

### 5.6 Other views/components

Restyle all to light tokens and English:

- **SearchView**: result head, columns `Path`, `Size`, `Source`; path text
  truncation; snippet readable; deleted badge.
- **TagsView**: columns `Label`, `Path`, `Source`; chips light accent; empty
  and loading copy.
- **GrepView / grep bar**: light cards/borders; hit columns readable
  (offset, pattern, context); button `Scan image` / `Scanning…`.
- **TriageView**: panels/cards light; flag values `--green`; suspicious/
  deleted reason chips amber/red soft; clickable rows with hover + focus.
- **ReportView**: toolbar + preview iframe/`pre`; buttons light; report
  preview output itself may stay white; download button.
- **Unlock banner**: light amber/warning surface (e.g. `#FFF8E6` with
  `#B45309` text/border) instead of dark brown; input + button readable;
  never log passphrase.
- **BrowseDialog**: light modal:
  - backdrop `rgba(15, 23, 42, 0.35)`,
  - modal `--surface`/`--bg`, border `--line`, 8px radius, subtle shadow,
  - header/footer `--chrome`,
  - path row (`↑`, path input, `Open`), quick locations sidebar,
    filter input + `hidden` checkbox, rows with folder/file icons, `image`
    badge, sizes; selected row `--accent-soft`,
  - buttons `Select this folder`, `Select file`; responsive width
    `min(880px, 94vw)`, height `min(76vh, 680px)`.
  - Escape closes; clicking backdrop closes; same `/api/browse` API.
- **Preview** details as 5.4.
- **Empty states / toast**: light neutral empty state; error toast light red
  surface (`--red-soft`, border, `--red` text), dismiss on click.
- **Topbar / scrollbars**: light scrollbar thumb `#C3CCD8`, track
  transparent/`--bg`.

---

## 6. Full English copy requirements

All user-facing text must be English. Translate and audit at minimum:

### Frontend (`web/src/App.tsx`, `web/src/api.ts` if any)

- `TAMBAH DATA SOURCE` → `ADD DATA SOURCE` (or `Add Data Source`).
- `Tambah & index` → `Add & index`; `Mengindeks…` → `Indexing…`.
- `passphrase LUKS (opsional)` → `LUKS passphrase (optional)`.
- `SOURCES` stays; `Belum ada source.` → `No sources yet.`
- `forlite M3 · lokal 127.0.0.1` → `Forlite · local 127.0.0.1`.
- Source meta: `terkunci` → `locked`, `deleted` stays, `entry` singular/plural
  acceptable (`47 entries` preferred).
- Search: `cari nama file…` → `Search file names…`,
  `cari isi file (FTS5)…` → `Search file contents (FTS5)…`,
  `isi` → `content`, `semua` → `all`,
  `Hasil pencarian` → `Search results`,
  `Mencari…` → `Searching…`,
  `Tidak ada nama/path yang cocok.` → `No matching names or paths.`,
  `N hasil` → `N results`, `Path`, `Ukuran` → `Size`, `Source`.
- Browse / tree empty states:
  `Belum ada evidence` → `No evidence yet`,
  `Pilih file image lewat tombol Browse...` → `Pick an image file with the Browse button on the left. It is indexed immediately — no host step.`,
  `Browse file…`, `Pilih file untuk melihat isinya.` →
  `Select a file to preview its contents.`,
  `Memuat pohon direktori…` → `Loading directory tree…`,
  `Belum ada volume yang bisa dibaca.` → `No readable volumes yet.`,
  `(volume kosong)` → `(empty volume)`,
  `entri` → `entries`, `Buka semua` → `Expand all`,
  `Tutup semua` → `Collapse all`, `deleted` stays.
- Timeline: `Timeline`, `Waktu` → `Time`, `Nama / Path` → `Name / Path`,
  `Memuat timeline…` → `Loading timeline…`,
  `Belum ada file dengan mtime...` → `No files with a modified time (or all are deleted/outside the range).`,
  `N kejadian (mtime terbaru dulu)` → `N events (newest modified first)`.
- Tags: `Tag bukti` → `Evidence tags`,
  `Memuat tag…` → `Loading tags…`,
  `Belum ada tag...` → `No tags yet. Add one from the file preview panel.`,
  `N tag` → `N tags`, `Label` stays, `Path` stays.
- Preview: `Ukuran` → `Size`, `Diubah` → `Modified`, `Status` stays,
  `Text`/`Hex` stay, `preview dipotong` → `preview truncated`,
  `Memuat…` → `Loading…`, `Tag:` stays, `+ tag (Enter)` stays, `hapus tag` →
  `remove tag`.
- Unlock box: `volume terkunci...` → English explanation:
  `— locked volume. Enter the passphrase to unlock and index its contents.`
  and key-not-in-memory variant; `passphrase LUKS` → `LUKS passphrase`,
  `Membuka…` → `Unlocking…`, `Buka & index` → `Unlock & index`,
  `Muat kunci` → `Load key`, error `Passphrase LUKS kosong` →
  `LUKS passphrase is empty`.
- Grep: `Grep byte mentah` → `Raw byte grep`,
  `pola literal, mis. password` → `literal pattern, e.g. password`,
  `pola CTF` → `CTF patterns`, `semua source` → `all sources`,
  `Scanning…`, `Scan image`, `Scanning byte mentah...` → English,
  `Masukkan pola lalu klik “Scan image”.` → English empty state.
- Triage: `Triage CTF` → `CTF Triage`, `Triage` nav stays; translate all
  labels, toolbar options, notes, sections (`Flags`, `Suspicious names`,
  `Deleted files`, `Target`, `All sources`, `Quick`, `Run triage`, loading,
  empty states), reason labels if user-facing (keep raw machine reasons if
  backend identifiers, but display labels English).
- Report: `Report case` → `Case Report`; `Format`, `Quick`, `All sources`,
  `Generate report`, `Download`, preview/loading/error messages English.
- Browse dialog strings:
  `Pilih file atau folder evidence` → `Select evidence file or folder`,
  `tutup` → `Close`, `Naik satu folder` → `Go up one folder`,
  `LOKASI CEPAT` → `QUICK LOCATIONS`, `Home`/`Root /`/`/tmp` etc stay,
  `Folder kerja` → `Working folder`,
  `filter nama di folder ini…` → `Filter names in this folder…`,
  `hidden` stays, `Membaca folder…` → `Reading folder…`,
  `(folder kosong)` → `(empty folder)`,
  `(tidak ada yang cocok dengan filter)` → `(no matches for filter)`,
  `Terlalu banyak entri...` → `Too many entries; list truncated to 5000.`,
  `Pilih folder ini` → `Select this folder`, `Pilih file` → `Select file`,
  `link` stays, `image` badge stays.
- Toast/title/aria labels: `klik untuk menutup` → `click to dismiss`,
  tooltips (`Buka dialog browse path...`, `Cari isi teks file...`, etc.)
  translated.

### Backend user-facing errors / outputs

- `crates/forserver/src/main.rs`: API error messages surfaced in UI toast
  (e.g. browse errors `tidak bisa mengakses`, `tidak bisa membaca`, `bukan
  direktori atau file biasa`, `path file tidak punya direktori induk`, etc.)
  → English. Keep JSON keys/API contracts identical.
- `crates/forcore/src/report.rs`: report headings/labels/sections and HTML
  title → English (JSON key names unchanged).
- Check CLI `forcli` help/error/user output and `forcore` errors that reach
  the UI; translate user-facing text where practical without breaking tests
  that assert message strings (inspect tests first; update tests if they
  assert old copy).
- `run.sh`: banner, install/update/build/status/help/error messages in
  English (`Frontend: web/dist is up to date.`, `Backend: release binaries are
  up to date.`, status lines, banner description, etc.).
- README/docs: update UI examples/flags to match new defaults; full English
  docs preferred for consistency. `REDESIGN.md` stays as implementation brief.

Comments in code: concise English is fine; don't mass-reformat unrelated
files.

---

## 7. `case.db` handling

What it is: forlite's per-case SQLite DB (source/volume/node index, FTS5,
tags, non-secret LUKS metadata, state). Not evidence, no passphrase/master
key stored. The old topbar displayed the DB path because `App.tsx` rendered
`st?.case`.

Requirements:

1. **Remove DB path display from UI entirely** (topbar `.case-path` element
   and CSS). `/api/state` may keep `case` JSON field for compatibility.
2. `run.sh`: change default case location from `$ROOT/case.db` to
   `${XDG_DATA_HOME:-$HOME/.local/share}/forlite/case.db` (create parent dir
   automatically). Keep `--case PATH` and `FORLITE_CASE` override. Update
   help/usage text and README examples accordingly.
3. Do not create/keep `case.db` in the repo root by default; `.gitignore`
   still ignores `*.db`, `logs/`. If a stale root `case.db` exists, it is just
   old case metadata; do not delete without user confirmation if they still
   need its sources/tags.
4. Preview/browse must never mention the case DB path.

---

## 8. Implementation map (current code anchors)

Approx line numbers at base commit; re-check before editing.

- `web/src/App.tsx` (~1785 lines)
  - imports/types: `Node`, `TreeResult`, `BrowseResult`, etc.
  - helper functions `fmtSize`, `modeString`, `fmtTime`, `buildTree`,
    `flattenTree`.
  - `App` state: `sourceId`, `tree`, `collapsed`, `revealId`, `revealSeq`,
    `browseOpen`, `selected`, `content`, `view`, search, panels, unlock,
    add form, etc.
  - tree load effect `/api/tree?volume_id=`.
  - sidebar JSX ~620–690 (add-box, source list, `.case-path` in topbar
    ~549, `.pathbar`).
  - center branches: Grep, Timeline, Tags, Triage, Report, Search, empty,
    TreeView.
  - preview aside; BrowseDialog mount; toast.
  - `SearchView`, `TimelineView`, `TagsView`, `GrepView`, `TriageView`,
    `ReportView`, `TreeView` (~1299), `BrowseDialog` (~1455), `Preview`
    (~? near end).
- `web/src/styles.css` (~1244 lines): current dark theme tokens/components;
  replace tokens/theme and restyle all classes; add splitter/sidebar
  collapse/preview hidden styles, column header styles, light modal/toast/
  unlock/triage/report styles. Existing tree/modal classes to adapt:
  `.tree-wrap`, `.tree-toolbar`, `.tree-scroll`, `.tree-virtual`,
  `.tree-row`, `.tree-chev`, `.tree-name`, `.tree-size` (add
  `.tree-mtime`/header), `.modal-backdrop`, `.modal`, `.browse-*`.
- `web/src/api.ts`: types already include `TreeResult`, `BrowseEntry`,
  `BrowseShortcut`, `BrowseResult`; check no copy changes needed.
- `crates/forserver/src/main.rs`: routes `/api/tree`, `/api/browse`,
  `/api/dir`, etc.; only translate user-facing errors; do not change API
  shapes.
- `crates/forcore/src/report.rs`: English report templates.
- `run.sh`: English copy + default case path change; keep auto-install/update/build
  logic, git update, build detection, banner, PID/log handling from commit
  `af5ee4a`.
- `README.md`: document new UI behavior, default case path, English copy.

Suggested implementation order:

1. CSS tokens + light theme migration across existing components (mechanical
   first; verify UI still works).
2. English copy migration + remove `.case-path` from header.
3. Topbar/sidebar redesign + hideable sidebar + localStorage + Ctrl/Cmd+B.
4. Tree: default collapsed, Size/Modified columns + sticky header + widths +
   reveal behavior + virtualization row height.
5. Preview pane auto-show/hide + close + drag/keyboard splitter + min widths
   + persistence + resize clamp.
6. Timeline/Search/Tags/Triage/Report/Grep/Browse/Preview light polish +
   English empty/error states.
7. `run.sh` default case path/English banner + README; build + tests + manual
   browser verification; commit with clear message.

---

## 9. Interaction / accessibility details

- Focus visible on all controls (`outline`/ring using accent); do not remove
  focus styles.
- Buttons vs divs: clickable rows/buttons should be real `<button>` where
  practical or have `role`, `tabIndex`, keyboard Enter/Space handling; tree
  rows currently divs — keep click behavior, ensure clickable elements have
  `cursor: pointer`, and add keyboard/toggle affordances where feasible
  (at minimum splitter, sidebar toggle, modal Escape, buttons).
- Sidebar toggle: `aria-expanded`, `aria-controls`, visible label/tooltip.
- Splitter: keyboard operable, `role="separator"`, visible focus, no
  keyboard trap.
- Modal: `role="dialog"`, `aria-modal="true"`, label, focus path input or
  filter on open, Escape closes; backdrop click closes.
- `prefers-reduced-motion: reduce` disables width/opacity transitions.
- Do not rely on color alone: deleted has badge + strikethrough; selected has
  tint + accent bar; locked/source state has text.
- Light contrast minimum 4.5:1 for text; verify muted/micro text against
  both `--bg` and `--chrome`/`--accent-soft`.
- Keyboard scrolling: sticky header shouldn't obscure focused rows; use
  `scroll-padding-top` if needed.
- Tables/containers: no horizontal page scroll; tree keeps fixed meta columns
  visible under drag constraints; if narrow viewport, preview collapses
  before tree columns are squeezed.

---

## 10. Verification checklist

Build/tests:

```bash
cd web && npm run build
cd .. && cargo build --release -p forserver
cargo test --workspace --release
```

Manual/headless Chrome (CDP pattern used earlier; server via
`./run.sh --no-open --port 8798 --case /tmp/... --token testtoken` or direct
`./target/release/forlite-server`):

- [ ] Computed body/panel backgrounds match light tokens; no dark cyberpunk
      colors remain; no gradients; text contrast checked.
- [ ] Header does not contain `.case/db` path or `.case-path`.
- [ ] All visible UI labels/placeholders/errors are English (spot-check
      sidebar, search, timeline, tags, triage, report, grep, unlock, browse
      modal, preview, toasts).
- [ ] Sidebar hides/shows via topbar button and Ctrl/Cmd+B; persists after
      reload; hidden state gives center full width.
- [ ] Tree default: collapsed dirs, only root entries visible; Expand all /
      Collapse all work; row shows Name + Size + Modified; header labels
      `Name`, `Size`, `Modified`; column widths remain readable.
- [ ] Clicking file shows preview (auto-open); close `×` hides preview;
      Timeline/Search full width when preview hidden; clicking Timeline row
      reopens preview and reveals file in tree (ancestors expanded, centered).
- [ ] Splitter drag changes preview width; clamps at min tree 460 /
      min preview 300; keyboard arrows work; double-click resets; saved width
      persists after reload; resize window clamps without hiding Size/Modified.
- [ ] Timeline layout readable: time column ~142px not huge, path wide,
      size/source visible; sticky header; row click works.
- [ ] Browse dialog light/English; path navigation, filter, hidden toggle,
      quick locations, select file/folder works; Escape/backdrop closes.
- [ ] `run.sh` default case uses `~/.local/share/forlite/case.db` (or
      XDG_DATA_HOME) and still starts/banners/logs/status/stops; banner/status
      English; `--case`/`FORLITE_CASE` overrides still work.
- [ ] No passphrase in DB/WAL/log/localStorage; existing LUKS/triage/report
      tests pass.
- [ ] Tree performance remains smooth with many entries (virtualized, no
      full DOM render); no external font/CDN network requests.

---

## 11. Out of scope / guardrails

- Do not change reader/index/triage/report/LUKS logic beyond English copy.
- Do not add new heavy dependencies or a UI kit; keep React + Vite + TS.
- Do not execute the earlier evaluation backlog; it is intentionally deferred.
- Avoid global `cargo fmt` churn / unrelated file formatting; keep commits
  focused.
- Commit per logical milestone; final working tree should build and pass
  tests.

---

## 12. Quick decisions already made (use these unless user changes them)

- Light theme only for now; token-ready for possible dark mode later.
- Full English user-facing copy (UI, API errors, report, run.sh banner/docs).
- `case.db` hidden from frontend; `run.sh` default moved to
  `${XDG_DATA_HOME:-$HOME/.local/share}/forlite/case.db`.
- Tree starts fully collapsed; rows show Size + Modified.
- Left Sources sidebar hideable (`Ctrl/Cmd+B`, persisted).
- Preview auto-opens on file selection, auto-hides when none/closed; divider
  draggable + keyboard accessible + persisted with strict min widths.
- Timeline remains readable prioritized columns; preview absence gives it full
  width.
