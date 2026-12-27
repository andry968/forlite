import type { Node } from "./api";

export const KIND_DIR = 2;

export function fmtSize(n: number): string {
  if (n < 1024) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(1)} ${u[i]}`;
}

export function modeString(kind: number, mode: number): string {
  const t = kind === 2 ? "d" : kind === 3 ? "l" : "-";
  const bits: [number, string][] = [
    [0o400, "r"], [0o200, "w"], [0o100, "x"],
    [0o040, "r"], [0o020, "w"], [0o010, "x"],
    [0o004, "r"], [0o002, "w"], [0o001, "x"],
  ];
  let s = t;
  bits.forEach(([b, c], i) => {
    let ch = mode & b ? c : "-";
    if (i === 2 && mode & 0o4000) ch = "s";
    if (i === 5 && mode & 0o2000) ch = "s";
    if (i === 8 && mode & 0o1000) ch = "t";
    s += ch;
  });
  return s;
}

export function fmtTime(sec?: number): string {
  if (!sec) return "—";
  const d = new Date(sec * 1000);
  const p = (x: number) => String(x).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function fmtTimeFull(sec?: number): string {
  if (!sec) return "";
  return new Date(sec * 1000).toLocaleString();
}

export function fmtDate(sec?: number): string {
  if (!sec) return "—";
  return fmtTime(sec);
}

export function b64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function bytesToHexRows(bytes: Uint8Array, limit = 16 * 1024) {
  const m = Math.min(bytes.length, limit);
  const rows: { off: string; hex: string; ascii: string }[] = [];
  for (let o = 0; o < m; o += 16) {
    const chunk = bytes.subarray(o, Math.min(o + 16, m));
    let hex = "";
    let ascii = "";
    for (let i = 0; i < 16; i++) {
      hex += i < chunk.length ? chunk[i].toString(16).padStart(2, "0") + " " : "   ";
      if (i === 7) hex += " ";
      const c = i < chunk.length ? chunk[i] : 0;
      ascii += c >= 0x20 && c < 0x7f ? String.fromCharCode(c) : ".";
    }
    rows.push({ off: o.toString(16).padStart(8, "0"), hex, ascii });
  }
  return rows;
}

export function parentOf(p: string): string {
  if (p === "/") return "/";
  const i = p.lastIndexOf("/");
  return i <= 0 ? "/" : p.slice(0, i);
}

// M15.1: UI scale 110% is applied by layout CSS (html font-size 110% + rem).
// JS layout constants use base 100% numbers scaled with u().
export const UI = 1.1;
export const u = (n: number): number => n * UI;

export function defaultPreviewWidth(): number {
  const vw = typeof window === "undefined" ? 1280 : window.innerWidth;
  // Keep at least a full 16-byte hex row visible (see PREVIEW_MIN in App).
  return Math.min(u(660), Math.max(u(580), Math.round(vw * 0.36)));
}

export type TreeNode = {
  node: Node;
  children: TreeNode[];
};

export type TreeBuild = {
  roots: TreeNode[];
  dirIds: number[];
  total: number;
};

export type FlatRow = {
  t: TreeNode;
  depth: number;
  hasChildren: boolean;
  open: boolean;
};

/// Build a flat-node tree; folders first, then natural case-insensitive name
/// order. Orphans are attached at the root so they stay visible.
export function buildTree(nodes: Node[]): TreeBuild {
  const items: TreeNode[] = [];
  const dirByPath = new Map<string, TreeNode>();
  for (const n of nodes) {
    if (n.name === "$OrphanFiles" || n.path === "/" || n.path.startsWith("/$OrphanFiles/")) continue;
    const tn: TreeNode = { node: n, children: [] };
    items.push(tn);
    if (n.kind === KIND_DIR && !dirByPath.has(n.path)) dirByPath.set(n.path, tn);
  }
  const roots: TreeNode[] = [];
  for (const tn of items) {
    const p = parentOf(tn.node.path);
    if (p === "/" || p === tn.node.path) {
      roots.push(tn);
      continue;
    }
    const par = dirByPath.get(p);
    if (par && par !== tn) par.children.push(tn);
    else roots.push(tn);
  }
  const sortRec = (list: TreeNode[]) => {
    list.sort((a, b) => {
      const ad = a.node.kind === KIND_DIR ? 0 : 1;
      const bd = b.node.kind === KIND_DIR ? 0 : 1;
      if (ad !== bd) return ad - bd;
      return a.node.name.localeCompare(b.node.name, undefined, { numeric: true, sensitivity: "base" });
    });
    for (const t of list) if (t.children.length) sortRec(t.children);
  };
  sortRec(roots);
  const dirIds: number[] = [];
  for (const tn of items) if (tn.node.kind === KIND_DIR) dirIds.push(tn.node.id);
  return { roots, dirIds, total: items.length };
}

export function flattenTree(roots: TreeNode[], collapsed: Set<number>): FlatRow[] {
  const out: FlatRow[] = [];
  const stack: { t: TreeNode; depth: number }[] = [];
  for (let i = roots.length - 1; i >= 0; i--) stack.push({ t: roots[i], depth: 0 });
  while (stack.length) {
    const cur = stack.pop()!;
    const hasChildren = cur.t.children.length > 0;
    const open = hasChildren && !collapsed.has(cur.t.node.id);
    out.push({ t: cur.t, depth: cur.depth, hasChildren, open });
    if (open) {
      for (let i = cur.t.children.length - 1; i >= 0; i--) {
        stack.push({ t: cur.t.children[i], depth: cur.depth + 1 });
      }
    }
  }
  return out;
}

export function FolderIcon({ size = 15 }: { size?: number } = {}) {
  const dim = `${size / 16}rem`;
  return (
    <svg className="ico dir" style={{ width: dim, height: dim }} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M3 5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5z" />
    </svg>
  );
}

export function FileIcon() {
  return (
    <svg
      className="ico file"
      style={{ width: "0.9375rem", height: "0.9375rem" }}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
      <path d="M14 2v6h6" />
    </svg>
  );
}

export function ChevronIcon() {
  return (
    <svg style={{ width: "0.75rem", height: "0.75rem" }} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <path d="M9 6l6 6-6 6" />
    </svg>
  );
}

export function PanelIcon() {
  return (
    <svg style={{ width: "0.9375rem", height: "0.9375rem" }} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M9 4v16" />
    </svg>
  );
}

export function ProgressBar({
  stage,
  done,
  total,
  compact = false,
}: {
  stage: string;
  done: number;
  total: number;
  compact?: boolean;
}) {
  const pct = total > 0 ? Math.min(100, Math.max(0, Math.round((done / total) * 100))) : 0;
  return (
    <div className={"index-progress" + (compact ? " compact" : "")} role="status" aria-live="polite">
      <div className="index-progress-head">
        <span className="index-progress-stage">{stage}</span>
        <span className="mono index-progress-pct">{pct}%</span>
      </div>
      <div
        className="progress-track"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct}
        aria-label={stage}
      >
        <div className="progress-fill" style={{ width: `${pct > 0 ? pct : 2}%` }} />
      </div>
    </div>
  );
}

export function HexDump({ bytes }: { bytes: Uint8Array }) {
  const rows = bytesToHexRows(bytes);
  return (
    <div className="hexview">
      {rows.map((r) => (
        <div key={r.off} className="hexrow">
          <span className="hexoff">{r.off}</span>
          <span className="hexbytes">{r.hex}</span>
          <span className="hexascii">{r.ascii}</span>
        </div>
      ))}
    </div>
  );
}

export type MenuItem = {
  label?: string;
  onClick?: () => void;
  disabled?: boolean;
  title?: string;
  separator?: boolean;
};

export type MenuOpts = {
  // Plain "Copy": the selected text, else “Copy” text (name or note body).
  copyText?: string;
  // File name for the plain “Copy” item.
  copyName?: string;
  // Full path; adds a separate “Copy path” item.
  copyPath?: string;
  extra?: MenuItem[];
};

export type OpenMenu = (e: React.MouseEvent, opts?: MenuOpts) => void;
