import { useCallback, useEffect, useState } from "react";
import { api, type McpInstallResult, type McpStatus } from "./api";
import { type OpenMenu } from "./util";

export function McpView({ openMenu }: { openMenu?: OpenMenu }) {
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<"install" | "disconnect" | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);

  const load = useCallback(() => {
    api<McpStatus>("/api/mcp/status")
      .then((s) => {
        setStatus(s);
        setErr(null);
      })
      .catch((e) => setErr(String(e?.message ?? e)));
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const run = async (kind: "install" | "disconnect") => {
    setBusy(kind);
    setMsg(null);
    setErr(null);
    try {
      const res = await api<McpInstallResult>(`/api/mcp/${kind}`, {
        method: "POST",
        body: JSON.stringify({}),
      });
      if (res.harnesses) {
        setStatus((s) => (s ? { ...s, harnesses: res.harnesses } : s));
      }
      const lines = (res.results ?? []).map((r) => {
        if (r.error) return `${r.name}: ${r.error}`;
        if (!r.changed) return `${r.name}: ${kind === "install" ? "already connected" : "nothing to disconnect"}`;
        const tail = r.backup ? ` (backup: ${r.backup})` : "";
        return `${r.name}: ${kind === "install" ? "connected" : "disconnected"}${tail}`;
      });
      setMsg(
        lines.length > 0
          ? lines.join("\n")
          : kind === "install"
            ? "No supported harness was detected. Copy a manual config snippet below."
            : "No connected harness was found."
      );
    } catch (e) {
      setErr(String((e as Error)?.message ?? e));
    } finally {
      setBusy(null);
    }
  };

  const copy = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(key);
      window.setTimeout(() => setCopied((c) => (c === key ? null : c)), 1400);
    } catch {
      setErr("Cannot copy to clipboard. Select the text and copy it manually.");
    }
  };

  const connectedCount = status?.harnesses.filter((h) => h.connected).length ?? 0;
  const installedCount = status?.harnesses.filter((h) => h.installed).length ?? 0;

  return (
    <div
      className="help-wrap mcp-wrap"
      data-scope="mcp"
      onContextMenu={openMenu ? (e) => openMenu(e) : undefined}
    >
      <div className="help-body mcp-body">
        <p className="muted small mcp-lead">
            <code>forlite-mcp</code> lets MCP clients (Claude Code, Claude Desktop, Cursor, Codex, OpenCode,
            hermes-agent, pi) read the open case over stdio. It uses the local server token from the runtime
            state file (header only). Evidence stays read-only; only tags and notes can be added. Tool calls
            are audited in <code>mcp_audit.jsonl</code> next to the case database.
          </p>

          {err && <div className="mcp-err" role="alert">{err}</div>}

          {!status && !err && <div className="muted small">Loading MCP status…</div>}

          {status && (
            <>
              <section className="mcp-section">
                <h4>Status</h4>
                <div className="mcp-kv">
                  <span>Case</span>
                  <b>
                    {status.case_open && status.case
                      ? `${status.case.title || status.case.id} (${status.case.id})`
                      : "No case open"}
                  </b>
                  <span>Port</span>
                  <b className="mono">{status.port}</b>
                  <span>State file</span>
                  <b className="mono mcp-break">{status.state_file}</b>
                  <span>Command</span>
                  <b className="mono">{status.command}</b>
                  <span>Env</span>
                  <b className="mono">
                    {status.env_var}={status.state_file}
                  </b>
                </div>
                {!status.case_open && (
                  <p className="muted small">
                    Open or create a case in this window before clients call tools. MCP tools return
                    NO_ACTIVE_CASE when no case is open.
                  </p>
                )}
              </section>

              <section className="mcp-section">
                <h4>Harnesses</h4>
                <div className="mcp-harness-actions">
                  <button
                    className="btn btn-primary small"
                    onClick={() => void run("install")}
                    disabled={busy !== null}
                    title="Detect installed harnesses, then merge only the forlite entry into each config (with backup)"
                  >
                    {busy === "install" ? "Installing…" : "Install & connect"}
                  </button>
                  <button
                    className="btn small"
                    onClick={() => void run("disconnect")}
                    disabled={busy !== null || connectedCount === 0}
                    title="Remove only the forlite entry from connected harness configs"
                  >
                    {busy === "disconnect" ? "Disconnecting…" : "Disconnect"}
                  </button>
                  <span className="muted small">
                    {installedCount} detected · {connectedCount} connected
                  </span>
                </div>
                <p className="muted small">
                  Install &amp; connect detects installed harnesses and writes only the <code>forlite</code>{" "}
                  entry. Each changed config is backed up to <code>&lt;name&gt;.bak</code>. Running it again
                  is a no-op when the entry is already current.
                </p>
                <div className="mcp-harness-list">
                  {status.harnesses.map((h) => (
                    <div key={h.id} className="mcp-harness-row">
                      <div className="mcp-harness-main">
                        <div className="mcp-harness-name">
                          {h.name}
                          <span className="muted small mono"> {h.id}</span>
                        </div>
                        <div className="muted small mono mcp-break">{h.config_path}</div>
                      </div>
                      <div className="mcp-badges">
                        <span className={"mcp-badge" + (h.installed ? " on" : "")}>
                          {h.installed ? "detected" : "not detected"}
                        </span>
                        <span className={"mcp-badge" + (h.connected ? " conn" : "")}>
                          {h.connected ? "connected" : "not connected"}
                        </span>
                      </div>
                    </div>
                  ))}
                </div>
                {msg && <pre className="mcp-result" role="status">{msg}</pre>}
              </section>

              <section className="mcp-section">
                <h4>Manual config</h4>
                <p className="muted small">
                  Copy a snippet if your client is not listed or you prefer to edit its config yourself.
                  Equivalent CLI: <code>{status.print_config_command}</code>
                </p>
                <div className="mcp-snippets-grid">
                  {status.snippets.map((s, i) => {
                    const key = `snippet-${i}`;
                    return (
                      <div key={key} className="mcp-snippet">
                        <div className="mcp-snippet-head">
                          <span>{s.label}</span>
                          <button className="btn small" onClick={() => void copy(key, s.content)}>
                            {copied === key ? "Copied" : "Copy"}
                          </button>
                        </div>
                        <pre>{s.content}</pre>
                      </div>
                    );
                  })}
                </div>
              </section>
            </>
          )}
      </div>
    </div>
  );
}
