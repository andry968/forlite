# Forlite

A lightweight digital forensics workbench for examining disk images.

Forlite lets you open an evidence image and start inspecting its contents
right away — no heavyweight setup, no external database server, and no
lengthy import process. It is designed to be fast to start, easy to run
locally, and careful with evidence: source images are always treated as
read-only.

## Highlights

- **Case-based workflow** — organize one or more evidence sources in a case,
  browse their contents, and pick up where you left off.
- **Fast indexing and search** — file listings, full-text content search, and
  name search across all sources in a case.
- **Timeline and overview** — see file activity over time and get a summary
  dashboard of sources, file types, and notable items.
- **Deleted files and carving** — list deleted entries and recover carved
  files such as images, PDFs, and archives by signature.
- **Artifacts** — review email messages and web browser history, downloads,
  and bookmarks found in the evidence.
- **Annotations** — tag files, keep analyst notes, and record case notes
  alongside the evidence.
- **Triage and reporting** — run automated checks for items of interest and
  export a case report in Markdown, HTML, or JSON.
- **Encrypted volumes** — unlock LUKS-encrypted volumes with a passphrase;
  keys are kept in memory only and never written to disk.
- **Multiple interfaces** — use the web interface, the command-line tool, or
  connect an AI assistant through the built-in MCP bridge.
- **Local and private** — everything runs on your own machine; the web
  interface binds to localhost and is protected by a session token.

## Supported images and filesystems

Forlite reads raw images (`.img`, `.dd`), VDI, VMDK, and qcow2 disk images,
including partitioned disks and LVM volumes. Filesystems include ext2/3/4,
NTFS, FAT12/16/32, exFAT, squashfs, and cpio archives. Additional formats
such as E01 and VHDX are supported through The Sleuth Kit when it is
installed.

## Installation

```bash
git clone https://github.com/andry968/forlite.git
cd forlite
chmod +x run.sh
./run.sh
```

The launcher checks dependencies, builds what is needed, and starts the
local server. Then open the local address printed in the terminal and create
or open a case. Useful options include `./run.sh --port 8790 --no-open`,
`./run.sh --status`, and `./run.sh --stop`.

## Evidence handling

Forlite never modifies the evidence images you open. Case data — indexes,
tags, and notes — is stored separately in a local case file, and removing a
source from a case only removes that case data, never the original file.

## License

See [LICENSE](LICENSE) (GPL-3.0-only).
