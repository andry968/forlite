// Keyboard shortcut registry (M10). The Help > Shortcuts table renders this
// list directly, so adding a shortcut here keeps the documentation in sync.

export type ShortcutGroup = "Navigation" | "Search" | "Panel" | "Dialog / Overlay";

export type ShortcutDef = {
  id: string;
  keys: string;
  label: string;
  group: ShortcutGroup;
  note?: string;
};

export const SHORTCUT_GROUPS: ShortcutGroup[] = ["Navigation", "Search", "Panel", "Dialog / Overlay"];

export const SHORTCUTS: ShortcutDef[] = [
  {
    id: "nav.tabs",
    group: "Navigation",
    keys: "Ctrl+1 … 9",
    label: "Go to Main, Overview, Timeline, Artifacts, Annotations, Triage, Report, MCP, or Help",
    note: "Not active while typing in an input.",
  },
  {
    id: "nav.subtab",
    group: "Navigation",
    keys: "Alt+1 … x",
    label: "Switch sub-tab in the active tab (Timeline, Artifacts, Annotations, Help)",
    note: "Help: 1 About, 2 Shortcuts, 3 Tools, 4 Version. Not active while typing in an input.",
  },
  {
    id: "nav.preview-tab",
    group: "Navigation",
    keys: "Alt+Z / X / C / V / B / N / M / ,",
    label: "Switch preview tab: Text, Hex, Metadata, Strings, Image, Archive, Document, Email",
    note: "Only tabs present on the current file. Alt keeps Ctrl+Z / X / C / V free for editing and copy.",
  },
  {
    id: "nav.list",
    group: "Navigation",
    keys: "↑ / ↓ · PgUp / PgDn · Home / End",
    label: "Move and activate the selection in the active list (Main tree, Timeline List, Artifacts, Annotations, Triage)",
    note: "Files open in the right preview pane as you move. In Timeline List, PgUp/PgDn scroll the list viewport without moving the cursor. Folders in the Main tree are selected only.",
  },
  {
    id: "nav.open",
    group: "Navigation",
    keys: "Enter",
    label: "Open the selected row, or expand/collapse the selected folder in the Main tree",
    note: "Not active while typing in an input.",
  },
  {
    id: "nav.add",
    group: "Navigation",
    keys: "Ctrl+O",
    label: "Add data source: show the sidebar and open the Browse dialog",
    note: "Not active while typing in an input.",
  },
  {
    id: "search.focus",
    group: "Search",
    keys: "/",
    label: "Focus the search box",
    note: "Not active while typing in an input.",
  },
  {
    id: "search.help",
    group: "Search",
    keys: "?",
    label: "Open Help > Shortcuts",
    note: "Not active while typing in an input.",
  },
  {
    id: "search.raw",
    group: "Search",
    keys: "Ctrl+Shift+R",
    label: "Open Raw scan (Aho-Corasick search over raw volume bytes)",
    note: "Not active while typing in an input.",
  },
  {
    id: "panel.sidebar",
    group: "Panel",
    keys: "Ctrl+B",
    label: "Show or hide the sources sidebar",
    note: "Not active while typing in an input.",
  },
  {
    id: "panel.selectall",
    group: "Panel",
    keys: "Ctrl+A",
    label: "Select all in the active section (scoped; never the whole page)",
    note: "Not active while typing in an input.",
  },
  {
    id: "panel.copy",
    group: "Panel",
    keys: "Ctrl+C",
    label: "Copy the selection inside the active section only",
    note: "Web and desktop (Tauri) both clamp copied text to the active section.",
  },
  {
    id: "panel.download",
    group: "Panel",
    keys: "Ctrl+D",
    label: "Download the selected file (choose a destination folder)",
    note: "Uses the same Save to… folder dialog as the Download context menu action. Not active while typing in an input.",
  },
  {
    id: "panel.see-main",
    group: "Navigation",
    keys: "Ctrl+M",
    label: "See in Main (reveal and open the selected file in the Main tree)",
    note: "Available on every tab except Main. Not active while typing in an input.",
  },
  {
    id: "preview.notes",
    group: "Panel",
    keys: "Ctrl+N",
    label: "Open the preview if closed and focus the analyst note input",
    note: "Not active while typing in an input.",
  },
  {
    id: "preview.hash",
    group: "Panel",
    keys: "Ctrl+H",
    label: "Open the preview if closed and compute file hashes (SHA-256, SHA-1, MD5)",
    note: "Not active while typing in an input.",
  },
  {
    id: "preview.tags",
    group: "Panel",
    keys: "Ctrl+T",
    label: "Open the preview if closed and focus the tag input",
    note: "Not active while typing in an input.",
  },
  {
    id: "dialog.close",
    group: "Dialog / Overlay",
    keys: "Esc",
    label: "Close the top menu, dialog, overlay, or preview; cancel editing in a field",
    note: "While typing in an input, Esc only cancels editing (blurs) and keeps the half-written text intact. Open dialogs handle Esc first.",
  },
];

export const SHORTCUT_PLATFORM_NOTE =
  "On macOS, Cmd works in place of Ctrl. Shortcuts do not fire while typing in an input, textarea, select, or editable field.";
