export type Node = {
  id: number;
  inode: number;
  name: string;
  path: string;
  kind: number; // 1=file 2=dir 3=link 4=other
  size: number;
  mode: number;
  uid: number;
  gid: number;
  mtime: number;
  deleted: boolean;
  volume_id?: number;
  source_id?: number;
  snippet?: string;
};

export type Tag = {
  id: number;
  node_id: number;
  label: string;
  created_at?: number;
  path?: string;
  name?: string;
  volume_id?: number;
  source_id?: number;
  deleted?: boolean;
};

export type TimelineEvent = {
  node_id: number;
  volume_id: number;
  source_id: number;
  inode: number;
  name: string;
  path: string;
  kind: number;
  size: number;
  mode: number;
  uid: number;
  gid: number;
  atime: number;
  mtime: number;
  ctime: number;
  crtime: number;
  deleted: boolean;
};

export type Stats = {
  total: number;
  dirs: number;
  files: number;
  deleted: number;
  bytes: number;
};

export type LuksMeta = {
  version: number;
  uuid: string;
  label?: string | null;
  cipher: string;
  mode: string;
  key_size: number;
  sector_size: number;
  data_offset: number;
  data_length: number;
  iv_tweak: number;
};

export type Volume = {
  id: number;
  idx: number;
  offset: number;
  length: number;
  fs_type: string;
  label: string | null;
  name?: string | null;
  luks?: LuksMeta | null;
  luks_locked?: boolean;
  key_in_memory?: boolean;
  stats: Stats;
};

export type Source = {
  id: number;
  path: string;
  format: string;
  size: number;
  state: string;
  error: string | null;
  volumes: Volume[];
};

export type CaseState = {
  case: string;
  sources: Source[];
};

export type TreeResult = { nodes: Node[] };

export type BrowseEntry = {
  name: string;
  path: string;
  is_dir: boolean;
  is_image: boolean;
  hidden: boolean;
  size: number;
  symlink: boolean;
};

export type BrowseShortcut = {
  name: string;
  path: string;
};

export type BrowseResult = {
  path: string;
  parent: string | null;
  shortcuts: BrowseShortcut[];
  entries: BrowseEntry[];
  truncated: boolean;
};

export type Content = {
  node: Node;
  tags: Tag[];
  preview: "text" | "hex";
  bytes_returned: number;
  truncated: boolean;
  data_base64: string;
};

export type GrepHit = {
  offset: number;
  pattern: number;
  pattern_text: string;
  context: string;
};

export type GrepSource = {
  work_path: string;
  bytes: number;
  elapsed_ms: number;
  mb_per_s: number;
  truncated: boolean;
  hits: GrepHit[];
};

export type GrepResult = { sources: GrepSource[] };

export type FlagLocation = {
  kind: string; // content | filename | raw
  path?: string;
  node_id?: number;
  deleted: boolean;
  offset?: number;
  in_file_offset?: number;
};

export type FlagFinding = {
  value: string;
  prefix: string;
  source_id: number;
  volume_id: number;
  volume_label?: string;
  path?: string;
  node_id?: number;
  deleted: boolean;
  offset?: number;
  in_file_offset?: number;
  locations: FlagLocation[];
};

export type NameFinding = {
  path: string;
  name: string;
  node_id: number;
  source_id: number;
  volume_id: number;
  volume_label?: string;
  deleted: boolean;
  size: number;
  reason: string;
};

export type DeletedFinding = {
  path: string;
  name: string;
  node_id: number;
  source_id: number;
  volume_id: number;
  volume_label?: string;
  size: number;
  mtime: number;
  inode: number;
};

export type TriageReport = {
  generated_at: number;
  quick: boolean;
  source_id?: number;
  flags: FlagFinding[];
  suspicious: NameFinding[];
  deleted: DeletedFinding[];
  notes: string[];
  stats: {
    volumes_scanned: number;
    volumes_skipped: number;
    files_scanned: number;
    bytes_file_scanned: number;
    bytes_raw_scanned: number;
    elapsed_ms: number;
  };
};

export const token = new URLSearchParams(location.search).get("token") ?? "";

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: {
      "content-type": "application/json",
      "x-forlite-token": token,
      ...(init?.headers ?? {}),
    },
  });
  if (!res.ok) {
    let msg = res.statusText;
    try {
      const j = await res.json();
      if (j?.error) msg = j.error;
    } catch {
      try {
        msg = await res.text();
      } catch {
        /* ignore */
      }
    }
    throw new Error(msg || `HTTP ${res.status}`);
  }
  return (await res.json()) as T;
}

export async function apiText(path: string, init?: RequestInit): Promise<{ text: string; contentType: string }> {
  const res = await fetch(path, {
    ...init,
    headers: {
      "x-forlite-token": token,
      ...(init?.headers ?? {}),
    },
  });
  if (!res.ok) {
    let msg = res.statusText;
    try {
      const j = await res.json();
      if (j?.error) msg = j.error;
    } catch {
      try {
        msg = await res.text();
      } catch {
        /* ignore */
      }
    }
    throw new Error(msg || `HTTP ${res.status}`);
  }
  return { text: await res.text(), contentType: res.headers.get("content-type") ?? "" };
}
