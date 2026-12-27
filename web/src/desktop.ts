import { api, type UpdateCheck } from "./api";

export const REPO_URL = "https://github.com/andry968/forlite";
export const OFFLINE_UPDATE_MESSAGE = "You need to be online to check for updates.";

export type InstallMode = "appimage" | "deb" | "nsis" | "portable" | "dev" | "web";

export type UpdateNotice = {
  version: string;
  notes?: string;
  date?: string;
  url?: string;
  debUrl?: string;
  debSignature?: string;
  releaseUrl: string;
  mode: InstallMode;
};

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function installMode(): Promise<InstallMode> {
  if (!isTauri()) return "web";
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const m = await invoke<string>("install_mode");
    if (m === "appimage") return "appimage";
    if (m === "deb") return "deb";
    if (m === "nsis") return "nsis";
    if (m === "portable") return "portable";
    return "dev";
  } catch {
    return "deb";
  }
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauri()) {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("open_url", { url });
  } else {
    window.open(url, "_blank", "noopener,noreferrer");
  }
}

export function releaseUrlFor(version: string): string {
  return `${REPO_URL}/releases/tag/v${version.replace(/^v/, "")}`;
}

type TauriUpdate = import("@tauri-apps/plugin-updater").Update;

export type CheckOutcome =
  | { status: "offline" }
  | { status: "up-to-date" }
  | { status: "available"; notice: UpdateNotice; update?: TauriUpdate };

function noticeFromTauri(update: TauriUpdate, mode: InstallMode): UpdateNotice {
  const raw = update.rawJson as Record<string, unknown> | undefined;
  const platforms = raw && typeof raw === "object" ? (raw.platforms as Record<string, unknown>) : undefined;
  const linux = platforms && typeof platforms === "object" ? (platforms["linux-x86_64"] as Record<string, unknown>) : undefined;
  const url = linux && typeof linux.url === "string" ? linux.url : undefined;
  const deb = raw && typeof raw === "object" ? (raw.deb as Record<string, unknown>) : undefined;
  const debUrl = deb && typeof deb.url === "string" ? deb.url : undefined;
  const debSignature = deb && typeof deb.signature === "string" ? deb.signature : undefined;
  return {
    version: update.version,
    notes: update.body ?? undefined,
    date: update.date ?? undefined,
    url,
    debUrl,
    debSignature,
    releaseUrl: releaseUrlFor(update.version),
    mode,
  };
}

async function serverCheck(): Promise<UpdateCheck> {
  return api<UpdateCheck>("/api/update-check");
}

export async function checkUpdateForUi(): Promise<CheckOutcome> {
  try {
    if (isTauri()) {
      const { check } = await import("@tauri-apps/plugin-updater");
      const update = await check({ timeout: 5000 });
      const mode = await installMode();
      if (!update) return { status: "up-to-date" };
      return { status: "available", notice: noticeFromTauri(update, mode), update };
    }
    const r = await serverCheck();
    if (!r.ok) return { status: "offline" };
    if (!r.update_available || !r.latest_version) return { status: "up-to-date" };
    return {
      status: "available",
      notice: {
        version: r.latest_version,
        notes: r.notes ?? undefined,
        date: r.pub_date ?? undefined,
        url: r.url ?? undefined,
        releaseUrl: r.release_url ?? releaseUrlFor(r.latest_version),
        mode: "web",
      },
    };
  } catch {
    return { status: "offline" };
  }
}

/// Silent startup check: short timeout, failures are ignored.
export async function silentUpdateNotice(): Promise<UpdateNotice | null> {
  try {
    if (isTauri()) {
      const { check } = await import("@tauri-apps/plugin-updater");
      const update = await check({ timeout: 4000 });
      if (!update) return null;
      const mode = await installMode();
      const notice = noticeFromTauri(update, mode);
      try {
        await update.close();
      } catch {
        /* ignore */
      }
      return notice;
    }
    const r = await serverCheck();
    if (!r.ok || !r.update_available || !r.latest_version) return null;
    return {
      version: r.latest_version,
      notes: r.notes ?? undefined,
      date: r.pub_date ?? undefined,
      url: r.url ?? undefined,
      releaseUrl: r.release_url ?? releaseUrlFor(r.latest_version),
      mode: "web",
    };
  } catch {
    return null;
  }
}

/// `.deb` auto-update (M15.1): download + minisign verify + pkexec apt-get
/// install in the Tauri backend; the backend stops the sidecar and restarts
/// the app after success.
export async function installDebUpdate(
  url: string,
  signature: string,
  version: string,
  onProgress?: (text: string) => void
): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  const { listen } = await import("@tauri-apps/api/event");
  const unlisten = await listen<{ stage: string; pct?: number }>("deb-update-progress", (ev) => {
    const p = ev.payload;
    if (p.stage === "downloading") {
      onProgress?.(typeof p.pct === "number" ? `Downloading update… ${p.pct}%` : "Downloading update…");
    } else if (p.stage === "verifying") onProgress?.("Verifying signature…");
    else if (p.stage === "waiting") onProgress?.("Waiting for administrator permission…");
    else if (p.stage === "installing") onProgress?.("Installing update…");
    else if (p.stage === "restarting") onProgress?.("Restarting…");
  });
  try {
    await invoke("install_deb_update", { url, signature, version });
  } finally {
    unlisten();
  }
}

export async function installAndRelaunch(
  update: TauriUpdate,
  onProgress?: (text: string) => void
): Promise<void> {
  let total = 0;
  let done = 0;
  onProgress?.("Downloading update…");
  await update.downloadAndInstall((ev) => {
    if (ev.event === "Started") {
      total = ev.data.contentLength ?? 0;
      onProgress?.("Downloading update…");
    } else if (ev.event === "Progress") {
      done += ev.data.chunkLength;
      const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
      onProgress?.(total > 0 ? `Downloading update… ${pct}%` : "Downloading update…");
    } else if (ev.event === "Finished") {
      onProgress?.("Installing update…");
    }
  });
  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
}
