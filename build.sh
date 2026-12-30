#!/usr/bin/env bash
#
# Build Next-TD from the repository root.
#
# Usage:
#   ./build.sh                  Release build of everything: the TUI (`next-td-tui`)
#                               and the desktop GUI app binary (`next-td`)
#   ./build.sh --dev            Debug build (much faster to compile)
#   ./build.sh --tui            Core + TUI only — no Node toolchain needed
#   ./build.sh --gui            Desktop GUI only
#   ./build.sh --bundles        Release + installable bundles (.dmg / .AppImage /
#                               .deb / .msi) via `cargo tauri build`; needs
#                               tauri-cli (`cargo install tauri-cli`)
#   ./build.sh --skip-frontend  Reuse the existing ui/build as is
#
# Why the frontend is built first, and why the GUI needs the custom-protocol
# feature: the GUI embeds the web bundle at compile time (`generate_context!`
# reads `ui/build`), and plain `cargo build` neither runs Tauri's
# `beforeBuildCommand` nor enables `tauri/custom-protocol` — without that
# feature the binary is a "dev" build that loads the Vite dev server
# (http://localhost:5173) instead of the embedded assets, and shows a white
# screen when no dev server is running. `cargo tauri dev/build` set it for you;
# this script sets it so the cargo-built binary runs standalone. It also
# (re)installs the frontend dependencies when node_modules is missing or older
# than the lockfile.

set -euo pipefail

cd "$(dirname "$0")"

UI_DIR="crates/next-td-gui/ui"
GUI_DIR="crates/next-td-gui"

MODE="release"
SCOPE="all"
BUNDLES="false"
SKIP_FRONTEND="false"

usage() { awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"; }

for arg in "$@"; do
  case "$arg" in
    --dev) MODE="debug" ;;
    --release) MODE="release" ;;
    --tui) SCOPE="tui" ;;
    --gui) SCOPE="gui" ;;
    --bundles|--tauri) BUNDLES="true" ;;
    --skip-frontend) SKIP_FRONTEND="true" ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $arg (try --help)" >&2; exit 2 ;;
  esac
done

log() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

# --- Frontend -----------------------------------------------------------------------------

if [[ "$SCOPE" != "tui" && "$SKIP_FRONTEND" != "true" && "$BUNDLES" != "true" ]]; then
  log "Frontend (SvelteKit)"
  command -v npm >/dev/null 2>&1 || {
    echo "npm not found — install Node 20+ or build with --tui / --skip-frontend" >&2
    exit 1
  }
  if [[ ! -d "$UI_DIR/node_modules" || "$UI_DIR/package-lock.json" -nt "$UI_DIR/node_modules" ]]; then
    (cd "$UI_DIR" && npm ci)
  fi
  (cd "$UI_DIR" && npm run build)
elif [[ "$BUNDLES" == "true" ]]; then
  # `cargo tauri build` runs beforeBuildCommand itself; just make sure deps exist.
  if [[ ! -d "$UI_DIR/node_modules" ]]; then
    (cd "$UI_DIR" && npm ci)
  fi
fi

# --- Rust ---------------------------------------------------------------------------------

cargo_build() {
  # No arrays: macOS still ships bash 3.2, where expanding an empty array under
  # `set -u` is an error.
  if [[ "$MODE" == "release" ]]; then
    cargo build --release "$@"
  else
    cargo build "$@"
  fi
}

if [[ "$BUNDLES" == "true" ]]; then
  log "Desktop bundles (cargo tauri build)"
  cargo tauri --version >/dev/null 2>&1 || {
    echo "tauri-cli not found — install it with: cargo install tauri-cli" >&2
    exit 1
  }
  if [[ "$MODE" == "release" ]]; then
    (cd "$GUI_DIR" && cargo tauri build)
  else
    (cd "$GUI_DIR" && cargo tauri build --debug)
  fi
else
  if [[ "$SCOPE" != "gui" ]]; then
    log "Core + TUI (cargo build, default workspace members)"
    cargo_build
  fi
  if [[ "$SCOPE" != "tui" ]]; then
    log "Desktop GUI (cargo build -p next-td-gui, embedded frontend)"
    # custom-protocol embeds ui/build; without it the binary wants the dev
    # server on localhost:5173 and white-screens when run standalone.
    cargo_build -p next-td-gui --features tauri/custom-protocol
  fi
fi

# --- Artifacts ----------------------------------------------------------------------------

BIN_DIR="target/debug"
[[ "$MODE" == "release" ]] && BIN_DIR="target/release"

log "Done"
[[ "$SCOPE" != "gui" ]] && [[ -f "$BIN_DIR/next-td-tui" ]] && echo "  TUI binary:    $BIN_DIR/next-td-tui"
[[ "$SCOPE" != "tui" ]] && [[ -f "$BIN_DIR/next-td" ]] && echo "  GUI binary:    $BIN_DIR/next-td"
[[ "$BUNDLES" == "true" ]] && echo "  Installers:    $BIN_DIR/bundle/"
