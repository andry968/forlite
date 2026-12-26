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
  atime?: number;
  mtime: number;
  ctime?: number;
  crtime?: number;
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
  case_id?: string | null;
  case_title?: string;
  case_path?: string;
  version?: string;
  sources: Source[];
};

export type CaseInfo = {
  id: string;
  title: string;
  created_at: number;
  updated_at: number;
  source_count: number;
};

export type CaseList = {
  cases: CaseInfo[];
  active: string | null;
  active_title: string | null;
  version?: string;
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
  writable?: boolean;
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
  writable?: boolean;
};

export type Content = {
  node: Node;
  tags: Tag[];
  preview: "text" | "hex";
  bytes_returned: number;
  truncated: boolean;
  data_base64: string;
};

export type HashInfo = {
  sha256: string;
  sha1: string;
  md5: string;
  size: number;
  computed_at: number;
  cached?: boolean;
};

export type Note = {
  id: number;
  node_id: number;
  body: string;
  created_at?: number;
  updated_at?: number;
  path?: string;
  name?: string;
  volume_id?: number;
  source_id?: number;
  deleted?: boolean;
};

export type FileInfo = {
  node: Node;
  volume_id: number;
  source_id: number;
  file_type: string;
  mime: string;
  category: string;
  viewer: string | null;
  mismatch?: string | null;
  encrypted?: string | null;
  notes?: Note[];
  hash: HashInfo | null;
};

export type MetaEntry = { key: string; value: string };
export type MetadataReport = {
  source: string;
  entries: MetaEntry[];
  file_type?: string;
};

export type StrHit = { offset: number; encoding: string; text: string };
export type StringsResult = {
  strings: StrHit[];
  scanned_bytes: number;
  truncated: boolean;
  file_size?: number;
  bytes_read?: number;
};

export type ArchiveEntry = {
  name: string;
  size: number;
  compressed: number;
  mtime: number;
  is_dir: boolean;
};

export type ArchiveList = {
  format: string;
  entries: ArchiveEntry[];
  entry_count: number;
};

export type ArchiveEntryPreview = {
  name: string;
  size: number;
  truncated: boolean;
  mode: "text" | "image" | "binary";
  mime: string;
  file_type: string;
  text: string | null;
  data_base64: string;
};

export type DocumentView =
  | { kind: "docx"; paragraphs: string[]; tables: number; images: string[]; truncated: boolean }
  | { kind: "xlsx"; sheets: { name: string; rows: string[][]; truncated: boolean }[] }
  | { kind: "pptx"; slides: { index: number; text: string }[] }
  | { kind: "unsupported"; message: string };

export type RawSlice = {
  source_id: number;
  source_path: string;
  file_size: number;
  offset: number;
  data_base64: string;
};

export type GrepHit = {
  offset: number;
  pattern: number;
  pattern_text: string;
  context: string;
};

export type GrepSource = {
  source_id?: number;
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
  confidence?: "high" | "candidate";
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

export type MismatchFinding = {
  path: string;
  name: string;
  node_id: number;
  source_id: number;
  volume_id: number;
  volume_label?: string;
  deleted: boolean;
  size: number;
  file_type: string;
  mime: string;
  reason: string;
};

export type EncryptedFinding = {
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

export type TriageReport = {
  generated_at: number;
  quick: boolean;
  source_id?: number;
  flags: FlagFinding[];
  suspicious: NameFinding[];
  mismatch?: MismatchFinding[];
  encrypted?: EncryptedFinding[];
  interesting?: NameFinding[];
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

// ---------------- M8 Overview ----------------

export type HistBucket = { start: number; end: number; allocated: number; deleted: number };
export type NameCount = { name: string; count: number };
export type SizeBucket = { label: string; count: number; bytes: number };
export type OverviewVolume = {
  source_id: number;
  volume_id: number;
  idx: number;
  source_path: string;
  fs_type: string;
  label: string | null;
  name: string | null;
  files: number;
  dirs: number;
  deleted: number;
  bytes: number;
  luks_locked: boolean;
};
export type OverviewFile = {
  node_id: number;
  volume_id: number;
  source_id: number;
  path: string;
  name: string;
  size: number;
  mtime: number;
  deleted: boolean;
};
export type OverviewTag = {
  id: number;
  node_id: number;
  label: string;
  created_at: number;
  path: string;
  name: string;
  volume_id: number;
  source_id: number;
  deleted: boolean;
};
export type OverviewNote = OverviewTag & { body: string; updated_at: number };
export type OverviewDiff = {
  ran: boolean;
  flags: number;
  suspicious: number;
  deleted_files: number;
  mismatch: number;
  encrypted: number;
  interesting: number;
  notes: string[];
};
export type Overview = {
  generated_at: number;
  sources: number;
  volumes: number;
  locked_volumes: number;
  entries: number;
  files: number;
  dirs: number;
  deleted: number;
  bytes: number;
  tag_count: number;
  note_count: number;
  indexing: boolean;
  timeline_min: number | null;
  timeline_max: number | null;
  dated_files: number;
  histogram: HistBucket[];
  extensions: NameCount[];
  sizes: SizeBucket[];
  per_volume: OverviewVolume[];
  top_largest: OverviewFile[];
  recent: OverviewFile[];
  tags_recent: OverviewTag[];
  tags_by_label: NameCount[];
  locked: OverviewVolume[];
  source_states: { id: number; path: string; state: string; error: string | null }[];
  notes: OverviewNote[];
  triage: OverviewDiff;
  triage_report?: TriageReport | null;
};

// ---------------- M10 Timeline Cluster ----------------

export type ClusterBucket = {
  start: number;
  end: number;
  allocated: number;
  deleted: number;
  total: number;
};
export type ClusterCell = {
  start: number;
  end: number;
  allocated: number;
  deleted: number;
  total: number;
};
export type ClusterLane = {
  key: string;
  label: string;
  allocated: number;
  deleted: number;
  total: number;
  cells: ClusterCell[];
};
export type TimelineCluster = {
  generated_at: number;
  source_id?: number | null;
  from?: number | null;
  to?: number | null;
  min: number | null;
  max: number | null;
  bucket_secs: number;
  lane_bucket_secs: number;
  dated_files: number;
  buckets: ClusterBucket[];
  lanes: ClusterLane[];
  notes: string[];
};

// ---------------- M10/M11 Deleted + Carved artifacts ----------------

export type DeletedFile = {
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
  fs_type?: string;
  volume_label?: string | null;
};
export type DeletedFilesResult = { total: number; files: DeletedFile[] };

export type CarvedFile = {
  volume_id: number;
  source_id: number;
  kind: string;
  ext: string;
  offset: number;
  size: number;
  preview_url?: string;
};
export type CarvedResult = {
  volumes_scanned: number;
  volumes_skipped: number;
  scanned_bytes: number;
  total_bytes: number;
  truncated: boolean;
  elapsed_ms: number;
  files: CarvedFile[];
  notes: string[];
};
export type CarvedInfo = {
  volume_id: number;
  source_id: number;
  kind: string;
  ext: string;
  offset: number;
  size: number;
  mime: string;
  file_type: string;
  category: string;
  mode: "text" | "image" | "pdf" | "binary";
  truncated: boolean;
  text: string | null;
  data_base64: string;
  preview_url: string;
};

// ---------------- M9 Artifacts ----------------

export type EmailSummary = {
  node_id: number;
  volume_id: number;
  source_id: number;
  path: string;
  name: string;
  index: number;
  date: string;
  from: string;
  to: string;
  subject: string;
  attachments: string[];
  size: number;
  truncated: boolean;
};
export type EmailScan = {
  messages: EmailSummary[];
  files_scanned: number;
  notes: string[];
  truncated: boolean;
};
export type EmailAttachment = {
  name: string;
  mime: string;
  size: number;
  preview_text?: string | null;
};
export type ParsedEmail = {
  index: number;
  date: string;
  from: string;
  to: string;
  cc: string;
  subject: string;
  message_id: string;
  body_text: string;
  body_html: string;
  attachments: EmailAttachment[];
  raw_size: number;
  truncated: boolean;
};
export type WebHistory = {
  time: number;
  url: string;
  title: string;
  host: string;
  ip_literal: boolean;
  visit_count: number;
  source_id: number;
  volume_id: number;
  node_id: number;
  path: string;
};
export type WebDownload = {
  time: number;
  url: string;
  host: string;
  ip_literal: boolean;
  target_path: string;
  total_bytes: number;
  received_bytes: number;
  state: string;
  source_id: number;
  volume_id: number;
  node_id: number;
  path: string;
};
export type WebBookmark = {
  title: string;
  url: string;
  host: string;
  ip_literal: boolean;
  folder: string;
  source_id: number;
  volume_id: number;
  node_id: number;
  path: string;
};
export type WebSearch = {
  time: number;
  engine: string;
  query: string;
  url: string;
  source_id: number;
  volume_id: number;
  node_id: number;
  path: string;
};
export type WebScan = {
  history: WebHistory[];
  downloads: WebDownload[];
  bookmarks: WebBookmark[];
  search: WebSearch[];
  files_scanned: number;
  notes: string[];
  truncated: boolean;
};

// ---------------- M12 MCP setup ----------------

export type McpHarnessInfo = {
  id: string;
  name: string;
  installed: boolean;
  connected: boolean;
  config_path: string;
  format: string;
};
export type McpSnippet = { label: string; language: string; content: string };
export type McpStatus = {
  port: number;
  state_file: string;
  case_open: boolean;
  case?: { id: string; title: string; path: string };
  command: string;
  env_var: string;
  manual: { command: string; args: string[]; env: Record<string, string> };
  harnesses: McpHarnessInfo[];
  snippets: McpSnippet[];
  print_config_command: string;
};
export type McpInstallOutcome = {
  harness: string;
  name: string;
  path: string;
  changed: boolean;
  backup?: string;
  error?: string;
};
export type McpInstallResult = {
  results: McpInstallOutcome[];
  harnesses: McpHarnessInfo[];
};

export type VersionInfo = {
  name: string;
  version: string;
  repo: string;
};

export type UpdateCheck = {
  ok: boolean;
  current_version: string;
  latest_version?: string;
  update_available: boolean;
  notes?: string;
  pub_date?: string;
  url?: string;
  release_url?: string;
  error?: string;
};

export const token = new URLSearchParams(location.search).get("token") ?? "";

export function carvedRawUrl(volumeId: number, offset: number, size: number, kind: string): string {
  const p = new URLSearchParams({
    volume_id: String(volumeId),
    offset: String(offset),
    size: String(size),
    kind,
    token,
  });
  return `/api/artifacts/carved/raw?${p.toString()}`;
}

export function rawUrl(volumeId: number, path: string, opts?: { download?: boolean }): string {
  const p = new URLSearchParams({
    volume_id: String(volumeId),
    path,
    token,
  });
  if (opts?.download) p.set("download", "true");
  return `/api/raw?${p.toString()}`;
}

export type ApiInit = RequestInit & {
  /** Request timeout in ms (default 15000 for GET, none for other methods). 0 disables. */
  timeoutMs?: number;
};

export const API_TIMEOUT_MS = 15000;

// Fetch with an optional timeout/AbortController so light requests never stall
// the UI forever. Long operations (POST indexing/export/carve, explicit
// timeoutMs: 0) are never aborted.
async function fetchTimed(path: string, init: ApiInit | undefined, headers: HeadersInit): Promise<Response> {
  const { timeoutMs: optTimeout, signal: userSignal, ...rest } = init ?? {};
  const method = (rest.method ?? "GET").toUpperCase();
  const timeoutMs = optTimeout ?? (method === "GET" ? API_TIMEOUT_MS : 0);
  const ctrl = new AbortController();
  let timedOut = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const onUserAbort = () => ctrl.abort();
  if (userSignal) {
    if (userSignal.aborted) ctrl.abort();
    else userSignal.addEventListener("abort", onUserAbort, { once: true });
  }
  if (timeoutMs > 0) {
    timer = setTimeout(() => {
      timedOut = true;
      ctrl.abort();
    }, timeoutMs);
  }
  try {
    return await fetch(path, {
      ...rest,
      signal: ctrl.signal,
      headers,
    });
  } catch (e) {
    if (timedOut) throw new Error("Request timed out. The server did not respond in time.");
    throw e;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    userSignal?.removeEventListener("abort", onUserAbort);
  }
}

export async function api<T>(path: string, init?: ApiInit): Promise<T> {
  const res = await fetchTimed(path, init, {
    "content-type": "application/json",
    "x-forlite-token": token,
    ...(init?.headers ?? {}),
  });
  if (!res.ok) {
    let msg = res.statusText;
    try {
      const j = await res.json();
      if (j?.error) msg = j.error;
      else if (j?.message) msg = j.message;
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

export async function apiText(path: string, init?: ApiInit): Promise<{ text: string; contentType: string }> {
  const res = await fetchTimed(path, init, {
    "x-forlite-token": token,
    ...(init?.headers ?? {}),
  });
  if (!res.ok) {
    let msg = res.statusText;
    try {
      const j = await res.json();
      if (j?.error) msg = j.error;
      else if (j?.message) msg = j.message;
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
