#!/usr/bin/env bash
# Launcher forlite: cek/install dependency, update source jika perlu,
# build ulang bila ada perubahan, lalu jalankan server web lokal + banner.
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

Pemakaian:
  ./run.sh [opsi]

Opsi:
  -p, --port N        Port server web (default: 8765 / FORLITE_PORT)
      --case PATH     File case SQLite (default: $ROOT/case.db / FORLITE_CASE)
      --token TOKEN   Token sesi (default: acak / FORLITE_TOKEN)
      --no-open       Jangan buka browser otomatis
      --no-update     Lewati git fetch/pull (tetap cek build)
  -f, --foreground    Jalankan di depan (Ctrl+C untuk berhenti)
      --rebuild       Paksa build ulang frontend + backend
      --stop          Hentikan server yang berjalan dari pidfile
      --status        Tampilkan status server
  -h, --help          Tampilkan bantuan ini

Environment:
  FORLITE_PORT, FORLITE_CASE, FORLITE_TOKEN
  FORLITE_LOG_DIR  (default: $ROOT/logs)
  FORLITE_LOG_FILE (default: <log-dir>/forlite.log)
  FORLITE_PID_FILE (default: <log-dir>/forlite.pid)
EOF
}

CONFIGURED_CASE="${FORLITE_CASE:-}"
PORT="${FORLITE_PORT:-8765}"
TOKEN="${FORLITE_TOKEN:-}"
CASE_INPUT="$CONFIGURED_CASE"
NO_OPEN=0
FOREGROUND=0
DO_UPDATE=1
FORCE_REBUILD=0
ACTION="run"

while [ $# -gt 0 ]; do
  case "$1" in
    -p|--port)
      [ $# -ge 2 ] || die "opsi $1 butuh nilai"
      PORT="$2"
      shift 2
      ;;
    --case)
      [ $# -ge 2 ] || die "opsi $1 butuh nilai"
      CASE_INPUT="$2"
      shift 2
      ;;
    --token)
      [ $# -ge 2 ] || die "opsi $1 butuh nilai"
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
      die "argumen tidak dikenal: $1 (lihat --help)"
      ;;
  esac
done

case "$PORT" in
  ''|*[!0-9]*) die "port tidak valid: $PORT" ;;
esac
[ "$PORT" -ge 1 ] && [ "$PORT" -le 65535 ] || die "port di luar rentang 1..65535: $PORT"

if [ -z "$CASE_INPUT" ]; then
  CASE_INPUT="$ROOT/case.db"
fi
case "$CASE_INPUT" in
  /*) CASE="$CASE_INPUT" ;;
  *) CASE="$ROOT/$CASE_INPUT" ;;
esac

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
        info "Menghentikan forlite-server sebelumnya (PID $pid)…"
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
        ok "forlite-server dihentikan"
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
    say "forlite-server tidak sedang berjalan."
  fi
  exit 0
fi

if [ "$ACTION" = "status" ]; then
  if [ -f "$PID_FILE" ] && is_forlite_pid "$(cat "$PID_FILE" 2>/dev/null || true)"; then
    pid="$(cat "$PID_FILE")"
    url="$(cat "$URL_FILE" 2>/dev/null || echo "http://127.0.0.1:$PORT/?token=<lihat log>")"
    say "forlite-server RUNNING (PID $pid)"
    say "URL : $url"
    say "Log : $LOG_FILE"
    exit 0
  fi
  say "forlite-server tidak berjalan."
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
    info "Menginstall tool dasar: ${missing[*]}…"
    if ! apt_install "${missing[@]}"; then
      die "Tool berikut belum ada dan tidak bisa diinstall otomatis: ${missing[*]}. Install manual lalu jalankan lagi."
    fi
    ok "Tool dasar siap"
  fi
  # Sleuth Kit dipakai untuk fallback TSK (E01/NTFS/FAT); opsional.
  if ! have fls || ! have icat; then
    if [ "${FORLITE_SKIP_TSK:-0}" != "1" ]; then
      info "Sleuth Kit (fls/icat) belum ada — mencoba install paket sleuthkit (opsional)…"
      if apt_install sleuthkit; then
        ok "Sleuth Kit terpasang"
      else
        warn "Sleuth Kit tidak bisa diinstall otomatis; format non-native (E01/NTFS/FAT) mungkin terbatas."
      fi
    fi
  fi
}

ensure_rust() {
  if ! have cargo || ! have rustc; then
    info "Rust/Cargo belum ada — menginstall rustup (stable, profil minimal)…"
    if have curl; then
      curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    elif have wget; then
      wget -qO- https://sh.rustup.rs | sh -s -- -y --profile minimal
    else
      die "Rust belum ada dan curl/wget tidak tersedia untuk install rustup."
    fi
    if [ -f "$HOME/.cargo/env" ]; then
      # shellcheck disable=SC1091
      . "$HOME/.cargo/env"
    fi
    export PATH="$HOME/.cargo/bin:$PATH"
    have cargo || die "Cargo masih tidak ditemukan setelah instalasi rustup."
    ok "Rust/Cargo terpasang"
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
    info "Node.js 18+ / npm belum ada (atau terlalu lama) — mencoba install lewat apt…"
    if apt_install nodejs npm && have node && have npm && [ "$(node_major)" -ge 18 ]; then
      ok "Node.js $(node --version) + npm terpasang"
    else
      die "Butuh Node.js 18+ dan npm untuk build frontend. Install manual (mis. lewat nvm) lalu jalankan lagi."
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
    say "${C_DIM}Update: ada perubahan lokal, lewati git pull.${C_RESET}"
    return 0
  fi
  local fetch_ok=1
  if have timeout; then
    GIT_TERMINAL_PROMPT=0 timeout 12 git fetch --quiet 2>/dev/null || fetch_ok=0
  else
    GIT_TERMINAL_PROMPT=0 git fetch --quiet 2>/dev/null || fetch_ok=0
  fi
  if [ "$fetch_ok" -ne 1 ]; then
    say "${C_DIM}Update: remote tidak terjangkau, pakai versi lokal.${C_RESET}"
    return 0
  fi
  local behind ahead
  behind="$(git rev-list --count 'HEAD..@{u}' 2>/dev/null || echo 0)"
  ahead="$(git rev-list --count '@{u}..HEAD' 2>/dev/null || echo 0)"
  if [ "$behind" -gt 0 ] && [ "$ahead" -eq 0 ]; then
    info "Update: ada $behind commit baru di upstream — git pull --ff-only…"
    if git pull --ff-only --quiet; then
      ok "Source diperbarui ke $(git rev-parse --short HEAD)"
    else
      warn "git pull gagal; lanjut dengan versi lokal."
    fi
  elif [ "$ahead" -gt 0 ] && [ "$behind" -gt 0 ]; then
    warn "Update: branch lokal dan upstream berbeda; lewati git pull."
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
  info "Frontend: menginstall dependensi npm…"
  if [ -f "$ROOT/web/package-lock.json" ]; then
    (cd "$ROOT/web" && npm ci --no-audit --no-fund)
  else
    (cd "$ROOT/web" && npm install --no-audit --no-fund)
  fi
  ok "Dependensi frontend siap"
fi

if [ "$NEED_WEB_BUILD" -eq 1 ]; then
  info "Frontend: build ulang SPA (npm run build)…"
  (cd "$ROOT/web" && npm run build)
  ok "Frontend di-build ke web/dist"
else
  say "${C_DIM}Frontend: web/dist sudah terbaru.${C_RESET}"
fi
[ -f "$ROOT/web/dist/index.html" ] || die "web/dist/index.html tidak ditemukan setelah build."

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
  ok "Binary release siap (forlite + forlite-server)"
else
  say "${C_DIM}Backend: binary release sudah terbaru.${C_RESET}"
fi
[ -x "$SERVER_BIN" ] || die "Binary $SERVER_BIN tidak ditemukan setelah build."

# ---------- siapkan runtime ----------
mkdir -p "$LOG_DIR" || die "Tidak bisa membuat direktori log: $LOG_DIR"
mkdir -p "$(dirname "$CASE")" || die "Tidak bisa membuat direktori case: $(dirname "$CASE")"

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
  printf '  %sForlite%s — Autopsy legacy remake yang ringan & cepat\n' "$C_BOLD" "$C_RESET"
  printf '  Rust native + SQLite FTS5 · tanpa JVM · tanpa Solr · evidence read-only\n'
  printf '  %s%s%s\n' "$C_DIM" "$rule" "$C_RESET"
  printf '  %sStatus%s      : %s● %s%s\n' "$C_BOLD" "$C_RESET" "$C_GREEN" "$status" "$C_RESET"
  printf '  %sRunning di%s  : %s%s%s\n' "$C_BOLD" "$C_RESET" "$C_CYAN" "$URL" "$C_RESET"
  printf '  %sCase%s        : %s\n' "$C_BOLD" "$C_RESET" "$CASE"
  if [ -n "$pid" ]; then
    printf '  %sPID%s         : %s\n' "$C_BOLD" "$C_RESET" "$pid"
  fi
  printf '  %sLog%s         : %s\n' "$C_BOLD" "$C_RESET" "$LOG_FILE"
  printf '  %sIkuti log%s   : tail -f %s\n' "$C_BOLD" "$C_RESET" "$LOG_FILE"
  printf '  %sStop%s        : %s --stop%s\n' "$C_BOLD" "$C_RESET" "$(printf '%q' "$0")" "$( [ -n "$pid" ] && printf '  (atau kill %s)' "$pid" )"
  printf '  %s%s%s\n' "$C_DIM" "$rule" "$C_RESET"
  printf '  Tambah evidence lewat panel kiri / tombol %sBrowse…%s (raw, img, dd, VDI,\n' "$C_CYAN" "$C_RESET"
  printf '  VMDK, E01, qcow2, VHDX, LVM, LUKS). Tree isi volume langsung terbuka,\n'
  printf '  preview text/hex, cari nama/isi FTS5, Timeline, Tags, Triage CTF,\n'
  printf '  Report, dan raw grep — semua lokal di 127.0.0.1.\n'
  printf '  %s%s%s\n' "$C_CYAN" "$rule" "$C_RESET"
  printf '\n'
}

# Hentikan instance lama (kalau ada) sebelum start ulang.
stop_server 1

if (exec 3<>/dev/tcp/127.0.0.1/"$PORT") >/dev/null 2>&1; then
  die "Port $PORT sudah dipakai proses lain. Pilih port lain dengan --port N atau hentikan proses tersebut."
fi

OPEN_FLAG=()
[ "$NO_OPEN" -eq 1 ] && OPEN_FLAG=(--no-open)

printf '\n[%s] --- forlite start: port=%s case=%s ---\n' \
  "$(date '+%Y-%m-%d %H:%M:%S')" "$PORT" "$CASE" >>"$LOG_FILE"

if [ "$FOREGROUND" -eq 1 ]; then
  printf '%s\n' "$URL" >"$URL_FILE"
  printf '%s\n' "$$" >"$PID_FILE"
  print_banner "RUNNING (foreground — Ctrl+C untuk berhenti)" "$$"
  trap 'rm -f "$PID_FILE" "$URL_FILE"' EXIT
  "$SERVER_BIN" --case "$CASE" --port "$PORT" --token "$TOKEN" "${OPEN_FLAG[@]}" 2>&1 | tee -a "$LOG_FILE"
  exit 0
fi

nohup "$SERVER_BIN" --case "$CASE" --port "$PORT" --token "$TOKEN" "${OPEN_FLAG[@]}" \
  >>"$LOG_FILE" 2>&1 </dev/null &
PID=$!
printf '%s\n' "$PID" >"$PID_FILE"

health_check() {
  if have curl; then
    curl -fsS --max-time 1 "http://127.0.0.1:${PORT}/api/state?token=${TOKEN}" >/dev/null 2>&1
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
    warn "Server belum merespons dalam 8 detik; proses masih hidup (PID $PID)."
    warn "Cek log: $LOG_FILE"
  else
    warn "forlite-server gagal start. Cuplikan log terakhir ($LOG_FILE):"
    tail -n 20 "$LOG_FILE" >&2 || true
  fi
  rm -f "$PID_FILE" "$URL_FILE"
  exit 1
fi

printf '%s\n' "$URL" >"$URL_FILE"
print_banner "RUNNING" "$PID"
