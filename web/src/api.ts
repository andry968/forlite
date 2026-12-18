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

export type Volume = {
  id: number;
  idx: number;
  offset: number;
  length: number;
  fs_type: string;
  label: string | null;
  name?: string | null;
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
