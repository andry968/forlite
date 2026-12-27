# Forlite - Disk Forensics

### A lightweight digital forensics workbench built with Rust and MCP support. Connect your AI agent and start analyzing!

![Rust](https://img.shields.io/badge/Rust-1.x-orange?logo=rust)
![MCP](https://img.shields.io/badge/MCP-Supported-purple)
![Category](https://img.shields.io/badge/Category-Digital%20Forensics-red)
![License](https://img.shields.io/badge/License-GPL--3.0--only-blue)

Forlite is a local-first digital forensics workbench for examining disk images and investigating filesystem data. It combines native Rust readers, an interactive web interface, and an MCP bridge that lets compatible AI agents assist with case analysis.

## Why Forlite?

Forlite brings disk image examination, filesystem analysis, artifact review, and AI-agent integration into one lightweight local workbench.

- **Native Rust readers** for disk images, partitions, filesystems, and encrypted volumes.
- **Case-based workflow** with multiple evidence sources, search, timeline, and annotations.
- **Interactive web interface** for browsing evidence and reviewing artifacts.
- **MCP integration** for compatible AI agents to inspect the active case.
- **Read-only evidence access** to help preserve original source data.

## Features

| Feature | Description |
|---|---|
| Disk images | Raw, IMG, DD, VDI, VMDK, and QCOW2 support |
| Partitions | MBR and GPT |
| Filesystems | Native ext2/3/4, NTFS, FAT12/16/32, exFAT, SquashFS, and CPIO readers |
| Encrypted volumes | LUKS1 and LUKS2 unlock support |
| Volume management | LVM2 single-PV support |
| File search | Filename search and FTS5 content search |
| Timeline | File activity timeline with filtering and event clustering |
| Deleted files | Deleted-file listing and native signature carving |
| Artifacts | Email (EML/MBOX) and browser artifacts (Chrome/Chromium, Firefox) |
| Triage | Interesting-file rules, extension mismatch, encryption signals, and CTF-oriented indicators |
| Annotations | Evidence tags and analyst notes |
| Reports | Markdown, HTML, and JSON |
| MCP bridge | Case inspection and annotation tools for compatible AI agents |
| Desktop app | Linux x86_64 Tauri v2 bundle (.deb, AppImage) and Windows 11 x64 (NSIS installer, portable zip) with bundled server/MCP and signed updates |

## Performance

Selected measurements from local benchmarks. Results depend on hardware, build configuration, and storage.

| Operation | Dataset | Result |
|---|---:|---:|
| Native ext4 indexing | 2,011 entries | **9 ms** |
| VDI indexing | 1 GB virtual image | **26 ms** |
| VMDK indexing | 1 GB virtual image | **~26 ms** |
| SquashFS indexing | 303 files | **5 ms** |
| File read (including process startup) | - | **~2 ms** |
| FTS5 content search | ~2,600 text documents | **13–15 ms** |
| Timeline query | 500 entries | **10 ms** |
| Raw scan | 2 GB, 4 patterns, 12 threads | **373 ms** |

The raw scan benchmark used memory-backed `/tmp` (tmpfs), so it should not be treated as representative of ordinary disk I/O.

Large lists (Timeline List, Artifacts, Search, Grep) are virtualized: only the visible rows plus overscan are rendered. The Main tree also coalesces scroll updates with `requestAnimationFrame`. Arrow-key navigation in lists moves a cursor only; the preview opens on Enter or click, so holding a key does not fetch preview data until you open an item. In a 30,518-entry case, Timeline (500 events) renders 48 rows and Deleted (503 files) renders 48 rows; Search (209 results) renders 31 rows.

## Supported Formats

| Category | Formats |
|---|---|
| Disk images | RAW, IMG, DD, VDI, VMDK, QCOW2 |
| Additional image formats | E01 and VHDX through Sleuth Kit |
| Filesystems | ext2/3/4, NTFS, FAT12/16/32, exFAT, SquashFS 4.0, CPIO newc |
| Partition tables | MBR, GPT |
| Encrypted volumes | LUKS1, LUKS2 |
| Volume management | LVM2 (single PV) |
| Archives | ZIP, TAR, GZIP, XZ, Zstandard |
| Email | EML, MBOX |
| Browser artifacts | Chrome, Chromium, Firefox |

XFS and Btrfs are detected, but do not currently have native filesystem readers.

## Getting Started

### Requirements

- Linux environment
- Rust toolchain
- Node.js 20+ and npm
- Optional: Sleuth Kit for additional image/filesystem support

On supported Debian-based systems, the launcher can check for and install missing dependencies.

### Run Forlite

Clone the repository and start the launcher:

```bash
git clone https://github.com/andry968/forlite.git
cd forlite
./run.sh
```

Useful options:

```bash
./run.sh --no-open
./run.sh --port 8790
./run.sh --cases-dir /path/to/forlite-cases
./run.sh --status
./run.sh --stop
```

By default, Forlite opens its local web interface. The server binds to `127.0.0.1`.

## Desktop App (Linux x86_64)

Forlite is also available as a desktop app (Tauri v2) for Debian/Ubuntu-based Linux. The app
bundles `forlite-server` and `forlite-mcp`, starts the local server on a random `127.0.0.1`
port, and opens it in a native window. Closing the window stops the server.

Download the latest `.deb` or `.AppImage` from GitHub Releases:
<https://github.com/andry968/forlite/releases/latest>.

Install dependencies and the `.deb` package:

```bash
sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 libjavascriptcoregtk-4.1-0 libsoup-3.0-0 librsvg2-2
sudo apt install ./Forlite_0.1.3_amd64.deb
```

Or run the AppImage directly:

```bash
chmod +x Forlite_0.1.3_amd64.AppImage
./Forlite_0.1.3_amd64.AppImage
```

The AppImage does **not** bundle WebKitGTK/GTK; those system libraries must already be installed
(the same packages listed above, without the `-dev` headers). The `.deb` package declares its
runtime dependencies automatically. Web mode with `./run.sh` remains supported alongside the
desktop app.

## Desktop App (Windows 11 x86_64)

Forlite is also available for **Windows 11 x64**. The app uses the WebView2 runtime that is
built into Windows 11 (WebView2 is not bundled), is offline-first, and bundles
`forlite-server.exe` and `forlite-mcp.exe`.

Download from GitHub Releases: <https://github.com/andry968/forlite/releases/latest>.

- **NSIS installer** (`Forlite_0.1.3_x64-setup.exe`): per-user install, no administrator
  rights required. It creates Start menu and desktop shortcuts and supports signed self-update.
- **Portable zip** (`Forlite_0.1.3_windows-x64-portable.zip`): extract the folder containing
  `forlite-desktop.exe`, `forlite-server.exe`, `forlite-mcp.exe`, and the `portable` marker.
  Cases and MCP state are stored under `data\` next to the app (`data\cases` and
  `data\forlite\active.json`). Move the whole folder to keep the data. You can also force
  portable mode with the environment variable `FORLITE_PORTABLE=1`; the server accepts
  `--data-dir <dir>`, `--cases-dir <dir>`, and `--state-file <file>`.

Windows notes:

- Default data locations when not in portable mode: cases in
  `%LOCALAPPDATA%\forlite\cases` and MCP state in `%LOCALAPPDATA%\forlite\active.json`.
  `FORLITE_STATE_FILE` and the server `--state-file` flag keep priority.
- MCP harness detection checks `%USERPROFILE%` (`\.claude.json`, `\.cursor\mcp.json`,
  `\.codex\config.toml`, `\.config\opencode\opencode.json`, `\.hermes\config.yaml`,
  `\.pi\agent\mcp.json`) and `%APPDATA%\Claude\claude_desktop_config.json`. The generated
  config runs the bundled `forlite-mcp.exe` and points `FORLITE_STATE_FILE` at the active state
  file (including the portable path).
- External tools (`fls`/`icat`, `exiftool`) remain optional and are loaded from `PATH`; native
  readers do not need them.
- Portable builds do not self-update. **Help › Version** opens the release page and shows the
  manual replace-folder instruction; the NSIS installer uses the signed Tauri updater.
- Code signing with Authenticode is optional and separate from the updater signing key.
  Unsigned builds may show a Windows SmartScreen warning.

### Updates

Open **Help › Version** to see the current version (from `/api/version`) and to check for updates.
The check is fail-safe: when the machine is offline or the request fails, Forlite shows
`You need to be online to check for updates.` and keeps working. A silent check also runs at
startup, and a new version shows a warning in the sidebar footer.

- **AppImage**: self-update is built in. Forlite downloads the new AppImage, verifies its signature,
  installs it, and relaunches.
- **`.deb`**: self-updates. Forlite downloads the new `.deb`, verifies its minisign signature,
  asks for administrator permission (`pkexec`), installs it with `apt-get`, and restarts the app.
  Builds that are not an installed `.deb` open the release page instead.
- **Windows NSIS**: self-updates through the Tauri updater with the same signing key. The
  per-user installer replaces the installed files and relaunches Forlite.
- **Windows portable**: shows the release link and instructions to download the new portable zip
  and replace the folder manually.
- **Web mode**: checks through the local server (`/api/update-check`, avoiding browser CORS) and
  links to the release page for a manual download.

### Web to Desktop Notes

- Shortcuts are the same registry in both modes (`Ctrl+1..9`, `Alt+1..x`, `/`, `?`, `Esc`,
  `Ctrl+O`, `Ctrl+B`, `Ctrl+A`, `Ctrl+C`). **Ctrl+C** copies only the selection inside the active
  section in both web and desktop modes.
- Desktop adds a bundled local server and `forlite-mcp`, a splash screen, single-instance behavior
  (launching a second window focuses the existing one), and signed AppImage self-updates.
- Web mode keeps working exactly as before through `./run.sh` and a browser.

## Investigation Workflow

### Web Interface

The local web interface provides:

- **Main** for browsing volumes, directories, and files.
- **Overview** for case statistics and activity summaries.
- **Timeline** for exploring file activity over time.
- **Artifacts** for reviewing deleted files, carved files, email, and browser data.
- **Annotations** for managing evidence tags and analyst notes.
- **Triage** for reviewing forensic signals and configured rules.
- **Report** for generating case reports.
- **Help** for application information, shortcuts, and tool references.

### MCP Integration

Forlite includes `forlite-mcp`, an MCP server that communicates over stdio and connects to the local Forlite server.

It exposes **13 tools, 3 resources, and 3 prompts** for working with the active case. Evidence inspection remains read-only; annotation tools can add tags and notes.

Supported agent integrations include:

- Claude Code
- Claude Desktop
- Cursor
- Codex
- OpenCode
- hermes-agent
- pi

The MCP setup dialog provides agent detection, installation and connection options, and manual configuration snippets.

## Evidence Integrity & Security

- Original evidence sources are accessed read-only.
- Case databases and investigation data are stored separately from source evidence.
- Removing a source from a case does not delete or modify the original evidence file.
- The local server binds to `127.0.0.1` and protects API requests with a session token.
- MCP requests authenticate through a token header.
- LUKS passphrases and unlocked volume keys are kept in memory and are not written to the case database, logs, or reports.

## License

This project is licensed under the **GNU General Public License v3.0 only**.

See [LICENSE](LICENSE) for details.
