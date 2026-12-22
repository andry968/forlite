#!/usr/bin/env bash
# Forlite launcher: check/install dependencies, update the source when needed,
# rebuild when files changed, then start the local web server + banner.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  C_RESET=$'\033[0m'
  C_BOLD=$'\033[1m'
  C_DIM=$'\033[2m'
  C_CYAN=$'\033[36m'
  C_GREEN=$'\033[32m'
  C_YEL=$'\033[33m'
  C_RED=$'\033[31m'
  C_MAG=$'\033[35m'
else
  C_RESET=""
  C_BOLD=""
  C_DIM=""
  C_CYAN=""
  C_GREEN=""
  C_YEL=""
  C_RED=""
  C_MAG=""
fi

say() { printf '%s\n' "$*"; }
ok() { printf '%s✓%s %s\n' "$C_GREEN" "$C_RESET" "$*"; }
info() { printf '%s→%s %s\n' "$C_CYAN" "$C_RESET" "$*"; }
warn() { printf '%s!%s %s\n' "$C_YEL" "$C_RESET" "$*" >&2; }
die() {
  printf '%serror:%s %s\n' "$C_RED" "$C_RESET" "$*" >&2
  exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

usage() {
  cat <<EOF
Forlite launcher

Usage:
  ./run.sh [options]

Options:
  -p, --port N        Web server port (default: 8765 / FORLITE_PORT)
      --cases-dir DIR Saved cases directory (default: ${XDG_DATA_HOME:-$HOME/.local/share}/forlite/cases / FORLITE_CASES_DIR)
      --case PATH     Open this SQLite case file directly (optional; default starts at the case landing page)
      --token TOKEN   Session token (default: random / FORLITE_TOKEN)
      --no-open       Do not open the browser automatically
      --no-update     Skip git fetch/pull (still checks the build)
  -f, --foreground    Run in the foreground (Ctrl+C to stop)
      --rebuild       Force rebuild of frontend + backend
      --stop          Stop the running server from the pidfile
      --status        Show server status
  -h, --help          Show this help

Environment:
  FORLITE_PORT, FORLITE_CASES_DIR, FORLITE_CASE, FORLITE_TOKEN
  FORLITE_LOG_DIR  (default: $ROOT/logs)
  FORLITE_LOG_FILE (default: <log-dir>/forlite.log)
  FORLITE_PID_FILE (default: <log-dir>/forlite.pid)
EOF
}

CONFIGURED_CASE="${FORLITE_CASE:-}"
PORT="${FORLITE_PORT:-8765}"
TOKEN="${FORLITE_TOKEN:-}"
CASES_DIR_INPUT="${FORLITE_CASES_DIR:-}"
CASE_INPUT="$CONFIGURED_CASE"
NO_OPEN=0
FOREGROUND=0
DO_UPDATE=1
FORCE_REBUILD=0
ACTION="run"

while [ $# -gt 0 ]; do
  case "$1" in
    -p|--port)
      [ $# -ge 2 ] || die "option $1 requires a value"
      PORT="$2"
      shift 2
      ;;
    --case)
      [ $# -ge 2 ] || die "option $1 requires a value"
      CASE_INPUT="$2"
      shift 2
      ;;
    --cases-dir)
      [ $# -ge 2 ] || die "option $1 requires a value"
      CASES_DIR_INPUT="$2"
      shift 2
      ;;
    --token)
      [ $# -ge 2 ] || die "option $1 requires a value"
      TOKEN="$2"
      shift 2
      ;;
    --no-open)
      NO_OPEN=1
      shift
      ;;
    --no-update)
      DO_UPDATE=0
      shift
      ;;
    -f|--foreground|--fg)
      FOREGROUND=1
      shift
      ;;
    --rebuild)
      FORCE_REBUILD=1
      shift
      ;;
    --stop)
      ACTION="stop"
      shift
      ;;
    --status)
      ACTION="status"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1 (see --help)"
      ;;
  esac
done

case "$PORT" in
  ''|*[!0-9]*) die "invalid port: $PORT" ;;
esac
[ "$PORT" -ge 1 ] && [ "$PORT" -le 65535 ] || die "port out of range 1..65535: $PORT"

if [ -z "$CASES_DIR_INPUT" ]; then
  CASES_DIR_INPUT="${XDG_DATA_HOME:-$HOME/.local/share}/forlite/cases"
fi
case "$CASES_DIR_INPUT" in
  /*) CASES_DIR="$CASES_DIR_INPUT" ;;
  *) CASES_DIR="$ROOT/$CASES_DIR_INPUT" ;;
esac
CASE=""
if [ -n "$CASE_INPUT" ]; then
  case "$CASE_INPUT" in
    /*) CASE="$CASE_INPUT" ;;
    *) CASE="$ROOT/$CASE_INPUT" ;;
  esac
fi

LOG_DIR="${FORLITE_LOG_DIR:-$ROOT/logs}"
LOG_FILE="${FORLITE_LOG_FILE:-$LOG_DIR/forlite.log}"
PID_FILE="${FORLITE_PID_FILE:-$LOG_DIR/forlite.pid}"
URL_FILE="${FORLITE_URL_FILE:-$LOG_DIR/forlite.url}"

is_forlite_pid() {
  local pid="$1"
  [ -n "$pid" ] || return 1
  kill -0 "$pid" 2>/dev/null || return 1
  if [ -r "/proc/$pid/cmdline" ]; then
    tr '\0' ' ' <"/proc/$pid/cmdline" 2>/dev/null | grep -q 'forlite-server'
  else
    ps -p "$pid" -o args= 2>/dev/null | grep -q 'forlite-server'
  fi
}

stop_server() {
  local quiet="${1:-0}"
  local stopped=0
  if [ -f "$PID_FILE" ]; then
    local pid
    pid="$(cat "$PID_FILE" 2>/dev/null || true)"
    if [ -n "$pid" ] && is_forlite_pid "$pid"; then
      if [ "$quiet" -eq 0 ]; then
        info "Stopping the previous forlite-server (PID $pid)…"
      fi
      kill "$pid" 2>/dev/null || true
      for _ in $(seq 1 40); do
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.1
      done
      if kill -0 "$pid" 2>/dev/null; then
        kill -9 "$pid" 2>/dev/null || true
      fi
      stopped=1
      if [ "$quiet" -eq 0 ]; then
        ok "forlite-server stopped"
      fi
    fi
    rm -f "$PID_FILE"
  fi
  rm -f "$URL_FILE"
  return 0
}

if [ "$ACTION" = "stop" ]; then
  if [ -f "$PID_FILE" ] && is_forlite_pid "$(cat "$PID_FILE" 2>/dev/null || true)"; then
    stop_server
  else
    rm -f "$PID_FILE" "$URL_FILE"
    say "forlite-server is not running."
  fi
  exit 0
fi

if [ "$ACTION" = "status" ]; then
  if [ -f "$PID_FILE" ] && is_forlite_pid "$(cat "$PID_FILE" 2>/dev/null || true)"; then
    pid="$(cat "$PID_FILE")"
    url="$(cat "$URL_FILE" 2>/dev/null || echo "http://127.0.0.1:$PORT/?token=<see log>")"
    say "forlite-server RUNNING (PID $pid)"
    say "URL : $url"
    say "Log : $LOG_FILE"
    exit 0
  fi
  say "forlite-server is not running."
  exit 1
fi

# ---------- cek / install dependency ----------
if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi
if ! have node; then
  NVM_BIN="$(ls -d "$HOME"/.nvm/versions/node/*/bin 2>/dev/null | sort -V | tail -n 1 || true)"
  if [ -n "$NVM_BIN" ] && [ -x "$NVM_BIN/node" ]; then
    export PATH="$NVM_BIN:$PATH"
  fi
fi

SUDO=()
if [ "$(id -u)" -ne 0 ] && have sudo; then
  SUDO=(sudo)
fi

apt_install() {
  have apt-get || return 1
  if [ "$(id -u)" -ne 0 ] && [ "${#SUDO[@]}" -eq 0 ]; then
    return 1
  fi
  "${SUDO[@]}" apt-get update -qq >/dev/null 2>&1 || true
  "${SUDO[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@"
}

ensure_base_tools() {
  local missing=()
  have curl || missing+=(curl)
  have git || missing+=(git)
  { have cc || have gcc; } || missing+=(build-essential)
  if [ "${#missing[@]}" -gt 0 ]; then
    info "Installing base tools: ${missing[*]}…"
    if ! apt_install "${missing[@]}"; then
      die "These tools are missing and cannot be installed automatically: ${missing[*]}. Install them manually and run again."
    fi
    ok "Base tools ready"
  fi
  # Sleuth Kit dipakai untuk fallback TSK (E01/NTFS/FAT); opsional.
  if ! have fls || ! have icat; then
    if [ "${FORLITE_SKIP_TSK:-0}" != "1" ]; then
      info "Sleuth Kit (fls/icat) is missing — trying to install the sleuthkit package (optional)…"
      if apt_install sleuthkit; then
        ok "Sleuth Kit installed"
      else
        warn "Sleuth Kit could not be installed automatically; non-native formats (E01/NTFS/FAT) may be limited."
      fi
    fi
  fi
}

ensure_rust() {
  if ! have cargo || ! have rustc; then
    info "Rust/Cargo is missing — installing rustup (stable, minimal profile)…"
    if have curl; then
      curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    elif have wget; then
      wget -qO- https://sh.rustup.rs | sh -s -- -y --profile minimal
    else
      die "Rust is missing and neither curl nor wget is available to install rustup."
    fi
    if [ -f "$HOME/.cargo/env" ]; then
      # shellcheck disable=SC1091
      . "$HOME/.cargo/env"
    fi
    export PATH="$HOME/.cargo/bin:$PATH"
    have cargo || die "Cargo is still not found after installing rustup."
    ok "Rust/Cargo installed"
  fi
}

node_major() {
  node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0
}

ensure_node() {
  local need_install=0
  if ! have node || ! have npm; then
    need_install=1
  elif [ "$(node_major)" -lt 18 ]; then
    need_install=1
  fi
  if [ "$need_install" -eq 1 ]; then
    info "Node.js 18+ / npm is missing (or too old) — trying to install via apt…"
    if apt_install nodejs npm && have node && have npm && [ "$(node_major)" -ge 18 ]; then
      ok "Node.js $(node --version) + npm installed"
    else
      die "Node.js 18+ and npm are required to build the frontend. Install them manually (e.g. via nvm) and run again."
    fi
  fi
}

ensure_base_tools
ensure_rust
ensure_node

# ---------- update source (git) jika perlu ----------
update_source() {
  [ "$DO_UPDATE" -eq 1 ] || return 0
  [ -d "$ROOT/.git" ] || return 0
  have git || return 0
  if ! git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then
    return 0
  fi
  if [ -n "$(git status --porcelain 2>/dev/null || true)" ]; then
    say "${C_DIM}Update: local changes present, skipping git pull.${C_RESET}"
    return 0
  fi
  local fetch_ok=1
  if have timeout; then
    GIT_TERMINAL_PROMPT=0 timeout 12 git fetch --quiet 2>/dev/null || fetch_ok=0
  else
    GIT_TERMINAL_PROMPT=0 git fetch --quiet 2>/dev/null || fetch_ok=0
  fi
  if [ "$fetch_ok" -ne 1 ]; then
    say "${C_DIM}Update: remote not reachable, using the local version.${C_RESET}"
    return 0
  fi
  local behind ahead
  behind="$(git rev-list --count 'HEAD..@{u}' 2>/dev/null || echo 0)"
  ahead="$(git rev-list --count '@{u}..HEAD' 2>/dev/null || echo 0)"
  if [ "$behind" -gt 0 ] && [ "$ahead" -eq 0 ]; then
    info "Update: $behind new commit(s) upstream — git pull --ff-only…"
    if git pull --ff-only --quiet; then
      ok "Source updated to $(git rev-parse --short HEAD)"
    else
      warn "git pull failed; continuing with the local version."
    fi
  elif [ "$ahead" -gt 0 ] && [ "$behind" -gt 0 ]; then
    warn "Update: local and upstream branches diverged; skipping git pull."
  fi
}
update_source

# ---------- build frontend jika perlu ----------
NEED_WEB_BUILD=0
if [ "$FORCE_REBUILD" -eq 1 ] || [ ! -f "$ROOT/web/dist/index.html" ]; then
  NEED_WEB_BUILD=1
elif [ -d "$ROOT/web/src" ] && [ -n "$(find "$ROOT/web/src" -type f -newer "$ROOT/web/dist/index.html" -print -quit 2>/dev/null || true)" ]; then
  NEED_WEB_BUILD=1
else
  for f in web/index.html web/package.json web/package-lock.json web/vite.config.ts web/tsconfig.json web/tsconfig.app.json web/tsconfig.node.json; do
    if [ -f "$ROOT/$f" ] && [ "$ROOT/$f" -nt "$ROOT/web/dist/index.html" ]; then
      NEED_WEB_BUILD=1
      break
    fi
  done
fi

WEB_INSTALL_MARKER="$ROOT/web/node_modules/.package-lock.json"
NEED_NPM_INSTALL=0
if [ ! -d "$ROOT/web/node_modules" ] || [ ! -f "$WEB_INSTALL_MARKER" ]; then
  NEED_NPM_INSTALL=1
else
  for f in web/package.json web/package-lock.json; do
    if [ -f "$ROOT/$f" ] && [ "$ROOT/$f" -nt "$WEB_INSTALL_MARKER" ]; then
      NEED_NPM_INSTALL=1
      break
    fi
  done
fi

if [ "$NEED_NPM_INSTALL" -eq 1 ]; then
  info "Frontend: installing npm dependencies…"
  if [ -f "$ROOT/web/package-lock.json" ]; then
    (cd "$ROOT/web" && npm ci --no-audit --no-fund)
  else
    (cd "$ROOT/web" && npm install --no-audit --no-fund)
  fi
  ok "Frontend dependencies ready"
fi

if [ "$NEED_WEB_BUILD" -eq 1 ]; then
  info "Frontend: rebuilding SPA (npm run build)…"
  (cd "$ROOT/web" && npm run build)
  ok "Frontend built to web/dist"
else
  say "${C_DIM}Frontend: web/dist is up to date.${C_RESET}"
fi
[ -f "$ROOT/web/dist/index.html" ] || die "web/dist/index.html not found after build."

# ---------- build backend jika perlu ----------
SERVER_BIN="$ROOT/target/release/forlite-server"
CLI_BIN="$ROOT/target/release/forlite"
NEED_RS_BUILD=0
if [ "$FORCE_REBUILD" -eq 1 ] || [ "$NEED_WEB_BUILD" -eq 1 ] || [ "$NEED_NPM_INSTALL" -eq 1 ]; then
  NEED_RS_BUILD=1
elif [ ! -x "$SERVER_BIN" ] || [ ! -x "$CLI_BIN" ]; then
  NEED_RS_BUILD=1
else
  OUTDATED="$(find "$ROOT/crates" "$ROOT/web/dist" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" -newer "$SERVER_BIN" -print -quit 2>/dev/null || true)"
  if [ -n "$OUTDATED" ]; then
    NEED_RS_BUILD=1
  fi
fi

if [ "$NEED_RS_BUILD" -eq 1 ]; then
  info "Backend: cargo build --release…"
  cargo build --release --workspace
  ok "Release binaries ready (forlite + forlite-server)"
else
  say "${C_DIM}Backend: release binaries are up to date.${C_RESET}"
fi
[ -x "$SERVER_BIN" ] || die "Binary $SERVER_BIN not found after build."

# ---------- pasang forlite-mcp ke PATH ----------
# Harness MCP clients spawn `forlite-mcp` by name; make sure it is reachable.
MCP_BIN="$ROOT/target/release/forlite-mcp"
if [ -x "$MCP_BIN" ]; then
  LOCAL_BIN="${XDG_BIN_HOME:-$HOME/.local/bin}"
  if mkdir -p "$LOCAL_BIN" 2>/dev/null; then
    ln -sf "$MCP_BIN" "$LOCAL_BIN/forlite-mcp" 2>/dev/null || true
  fi
  if [ -w /usr/local/bin ] 2>/dev/null; then
    ln -sf "$MCP_BIN" /usr/local/bin/forlite-mcp 2>/dev/null || true
  fi
fi

# ---------- siapkan runtime ----------
mkdir -p "$LOG_DIR" || die "Cannot create log directory: $LOG_DIR"
mkdir -p "$CASES_DIR" || die "Cannot create cases directory: $CASES_DIR"
if [ -n "$CASE" ]; then
  mkdir -p "$(dirname "$CASE")" || die "Cannot create case directory: $(dirname "$CASE")"
fi

if [ -z "$TOKEN" ]; then
  TOKEN="$(od -An -N16 -tx1 /dev/urandom 2>/dev/null | tr -d ' \n' || true)"
  if [ -z "$TOKEN" ] || [ "${#TOKEN}" -lt 16 ]; then
    TOKEN="$(date +%s)$$"
  fi
fi
URL="http://127.0.0.1:${PORT}/?token=${TOKEN}"

print_banner() {
  local status="$1"
  local pid="$2"
  local art
  art=$(
    cat <<'ART'
███████╗ ██████╗ ██████╗ ██╗     ██╗████████╗███████╗
██╔════╝██╔═══██╗██╔══██╗██║     ██║╚══██╔══╝██╔════╝
█████╗  ██║   ██║██████╔╝██║     ██║   ██║   █████╗
██╔══╝  ██║   ██║██╔══██╗██║     ██║   ██║   ██╔══╝
██║     ╚██████╔╝██║  ██║███████╗██║   ██║   ███████╗
╚═╝      ╚═════╝ ╚═╝  ╚═╝╚══════╝╚═╝   ╚═╝   ╚══════╝
ART
  )
  local rule="────────────────────────────────────────────────────────────────"
  printf '\n%s%s%s\n' "$C_CYAN" "$rule" "$C_RESET"
  printf '%s%s%s\n' "$C_CYAN" "$art" "$C_RESET"
  printf '%s%s%s\n' "$C_CYAN" "$rule" "$C_RESET"
  printf '  %sForlite%s — a lightweight, fast Autopsy legacy remake\n' "$C_BOLD" "$C_RESET"
  printf '  Rust native + SQLite FTS5 · no JVM · no Solr · read-only evidence\n'
  printf '  %s%s%s\n' "$C_DIM" "$rule" "$C_RESET"
  printf '  %sStatus%s      : %s● %s%s\n' "$C_BOLD" "$C_RESET" "$C_GREEN" "$status" "$C_RESET"
  printf '  %sRunning at%s  : %s%s%s\n' "$C_BOLD" "$C_RESET" "$C_CYAN" "$URL" "$C_RESET"
  if [ -n "$CASE" ]; then
    printf '  %sCase%s        : %s\n' "$C_BOLD" "$C_RESET" "$CASE"
  else
    printf '  %sCases dir%s   : %s\n' "$C_BOLD" "$C_RESET" "$CASES_DIR"
  fi
  if [ -n "$pid" ]; then
    printf '  %sPID%s         : %s\n' "$C_BOLD" "$C_RESET" "$pid"
  fi
  printf '  %sLog%s         : %s\n' "$C_BOLD" "$C_RESET" "$LOG_FILE"
  printf '  %sFollow log%s  : tail -f %s\n' "$C_BOLD" "$C_RESET" "$LOG_FILE"
  printf '  %sStop%s        : %s --stop%s\n' "$C_BOLD" "$C_RESET" "$(printf '%q' "$0")" "$( [ -n "$pid" ] && printf '  (or kill %s)' "$pid" )"
  printf '  %s%s%s\n' "$C_DIM" "$rule" "$C_RESET"
  printf '  Add evidence from the left panel / %sBrowse…%s button (raw, img, dd, VDI,\n' "$C_CYAN" "$C_RESET"
  printf '  VMDK, E01, qcow2, VHDX, LVM, LUKS). The volume tree starts collapsed,\n'
  printf '  preview text/hex, FTS5 name/content search, Timeline, Tags, CTF Triage,\n'
  printf '  Report, and raw grep — all local on 127.0.0.1.\n'
  printf '  %s%s%s\n' "$C_CYAN" "$rule" "$C_RESET"
  printf '\n'
}

# Hentikan instance lama (kalau ada) sebelum start ulang.
stop_server 1

if (exec 3<>/dev/tcp/127.0.0.1/"$PORT") >/dev/null 2>&1; then
  die "Port $PORT is already used by another process. Pick another port with --port N or stop that process."
fi

OPEN_FLAG=()
[ "$NO_OPEN" -eq 1 ] && OPEN_FLAG=(--no-open)

SERVER_ARGS=(--cases-dir "$CASES_DIR" --port "$PORT" --token "$TOKEN")
if [ -n "$CASE" ]; then
  SERVER_ARGS+=(--case "$CASE")
fi
SERVER_ARGS+=("${OPEN_FLAG[@]}")

printf '\n[%s] --- forlite start: port=%s cases_dir=%s case=%s ---\n' \
  "$(date '+%Y-%m-%d %H:%M:%S')" "$PORT" "$CASES_DIR" "${CASE:-landing}" >>"$LOG_FILE"

if [ "$FOREGROUND" -eq 1 ]; then
  printf '%s\n' "$URL" >"$URL_FILE"
  printf '%s\n' "$$" >"$PID_FILE"
  print_banner "RUNNING (foreground — Ctrl+C to stop)" "$$"
  trap 'rm -f "$PID_FILE" "$URL_FILE"' EXIT
  "$SERVER_BIN" "${SERVER_ARGS[@]}" 2>&1 | tee -a "$LOG_FILE"
  exit 0
fi

nohup "$SERVER_BIN" "${SERVER_ARGS[@]}" \
  >>"$LOG_FILE" 2>&1 </dev/null &
PID=$!
printf '%s\n' "$PID" >"$PID_FILE"

health_check() {
  if have curl; then
    curl -fsS --max-time 1 "http://127.0.0.1:${PORT}/api/cases?token=${TOKEN}" >/dev/null 2>&1
  else
    (exec 3<>/dev/tcp/127.0.0.1/"$PORT") >/dev/null 2>&1
  fi
}

READY=0
for _ in $(seq 1 80); do
  if ! kill -0 "$PID" 2>/dev/null; then
    break
  fi
  if health_check; then
    READY=1
    break
  fi
  sleep 0.1
done

if [ "$READY" -ne 1 ]; then
  if kill -0 "$PID" 2>/dev/null; then
    warn "Server did not respond within 8 seconds; the process is still alive (PID $PID)."
    warn "Check the log: $LOG_FILE"
  else
    warn "forlite-server failed to start. Last log lines ($LOG_FILE):"
    tail -n 20 "$LOG_FILE" >&2 || true
  fi
  rm -f "$PID_FILE" "$URL_FILE"
  exit 1
fi

printf '%s\n' "$URL" >"$URL_FILE"
print_banner "RUNNING" "$PID"
