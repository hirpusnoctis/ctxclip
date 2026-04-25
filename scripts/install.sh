#!/usr/bin/env bash
set -euo pipefail

# -----------------------------------------------------------------------------
# ctxclip installer
#
# This script builds and installs the local ctxclip Rust binary.
#
# It can also prepare optional MarkItDown support by creating a project-local
# Python virtual environment and installing `markitdown[all]` inside it.
#
# Design goals:
#
# - keep the script dependency-light;
# - avoid global Python installs;
# - keep terminal output clean and modern;
# - avoid Unicode borders/boxes that can render badly in some terminals;
# - make failures easy to debug by capturing noisy command output in logs.
#
# Required:
# - cargo
#
# Required only with --with-markitdown:
# - Python 3.10+
# -----------------------------------------------------------------------------

# Resolve the repository root from the location of this script.
#
# This makes the installer independent from the user's current working directory:
#
#   cd /tmp
#   /path/to/ctxclip/scripts/install.sh
#
# still builds the correct Cargo project.
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# Default install location.
#
# Users can override this either with an environment variable:
#
#   CTXCLIP_INSTALL_DIR=/custom/bin scripts/install.sh
#
# or with a CLI flag:
#
#   scripts/install.sh --install-dir /custom/bin
INSTALL_DIR="${CTXCLIP_INSTALL_DIR:-$HOME/.local/bin}"

# Build profile.
#
# Release is the default because this script is meant to install a usable binary.
# `--debug` is still useful while developing the installer itself.
PROFILE="release"

# Whether to create `.venv` and install MarkItDown.
#
# Disabled by default because ctxclip works without document conversion and
# MarkItDown pulls Python dependencies.
WITH_MARKITDOWN=0

# Path to the built ctxclip binary.
#
# Filled by build_binary().
BIN=""

# -----------------------------------------------------------------------------
# Color handling
#
# Color is enabled only when stdout is an interactive terminal and NO_COLOR is
# not set. This keeps redirected output and CI logs clean.
# -----------------------------------------------------------------------------

if [[ -t 1 && -z "${NO_COLOR:-}" ]]; then
  BOLD=$'\033[1m'
  DIM=$'\033[2m'
  CYAN=$'\033[36m'
  BLUE=$'\033[34m'
  GREEN=$'\033[32m'
  YELLOW=$'\033[33m'
  RED=$'\033[31m'
  RESET=$'\033[0m'
else
  BOLD=""
  DIM=""
  CYAN=""
  BLUE=""
  GREEN=""
  YELLOW=""
  RED=""
  RESET=""
fi

# -----------------------------------------------------------------------------
# Terminal output helpers
#
# The UI intentionally avoids box-drawing characters. They often look nice in
# screenshots but can become misaligned depending on terminal font, locale,
# Unicode width handling, and ANSI escape sequences.
#
# The `field` helper keeps key/value rows aligned without hardcoding spaces at
# each call site.
# -----------------------------------------------------------------------------

say() {
  printf '%s\n' "$*"
}

field() {
  local label="$1"
  local value="$2"

  # Labels are padded before the ANSI reset code is written. This keeps values
  # aligned when colors are enabled and when colors are disabled.
  printf '  %b%-13s%b %s\n' "$DIM" "${label}:" "$RESET" "$value"
}

header() {
  say
  say "${BOLD}${CYAN}ctxclip installer${RESET}"
  say "${DIM}Build, install, and optionally prepare document conversion support.${RESET}"
  say

  field "Root" "$ROOT_DIR"
  field "Install dir" "$INSTALL_DIR"
  field "Profile" "$PROFILE"

  if [[ "$WITH_MARKITDOWN" -eq 1 ]]; then
    field "MarkItDown" "enabled"
  else
    field "MarkItDown" "disabled"
  fi
}

step() {
  say
  say "${BOLD}${BLUE}==>${RESET} ${BOLD}$*${RESET}"
}

ok() {
  say "    ${GREEN}ok${RESET} $*"
}

note() {
  say "    ${DIM}$*${RESET}"
}

warn() {
  say "    ${YELLOW}warning:${RESET} $*"
}

die() {
  say "    ${RED}error:${RESET} $*" >&2
  exit 1
}

# -----------------------------------------------------------------------------
# Usage
# -----------------------------------------------------------------------------

usage() {
  cat <<EOF
ctxclip installer

Usage:
  scripts/install.sh [OPTIONS]

Options:
  --install-dir DIR    Install ctxclip into DIR (default: ~/.local/bin)
  --debug              Build the debug profile instead of release
  --with-markitdown    Create .venv and install markitdown[all]
  --help, -h           Show this help

Environment:
  CTXCLIP_INSTALL_DIR  Alternative install directory
  NO_COLOR             Disable ANSI color

Examples:
  scripts/install.sh
  scripts/install.sh --install-dir /usr/local/bin
  scripts/install.sh --with-markitdown
EOF
}

# -----------------------------------------------------------------------------
# Argument parsing
#
# The installer deliberately uses a tiny manual parser. Pulling in another tool
# for three flags would make the script harder to run on fresh systems.
# -----------------------------------------------------------------------------

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --install-dir)
        [[ $# -ge 2 ]] || {
          echo "missing value for --install-dir" >&2
          exit 2
        }

        INSTALL_DIR="$2"
        shift 2
        ;;

      --debug)
        PROFILE="debug"
        shift
        ;;

      --with-markitdown)
        WITH_MARKITDOWN=1
        shift
        ;;

      --help|-h)
        usage
        exit 0
        ;;

      *)
        usage >&2
        echo "unknown option: $1" >&2
        exit 2
        ;;
    esac
  done
}

# -----------------------------------------------------------------------------
# Small utilities
# -----------------------------------------------------------------------------

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

# Run a command quietly and capture stdout/stderr in a log file.
#
# Successful installs stay clean. When something fails, the captured log is
# printed so the user gets the real pip/cargo/python error instead of a vague
# installer message.
run_with_log() {
  local log_file="$1"
  shift

  if "$@" >"$log_file" 2>&1; then
    return 0
  fi

  cat "$log_file" >&2
  return 1
}

# Check whether a Python executable is at least Python 3.10.
#
# MarkItDown and its optional readers are generally friendlier on stable Python
# releases. The installer therefore prefers python3.12, python3.11, and
# python3.10 before falling back to python3.
python_is_supported() {
  local python="$1"

  "$python" - <<'PY' >/dev/null 2>&1
import sys
raise SystemExit(0 if sys.version_info >= (3, 10) else 1)
PY
}

choose_python() {
  local candidate

  for candidate in python3.12 python3.11 python3.10 python3; do
    if command -v "$candidate" >/dev/null 2>&1 && python_is_supported "$candidate"; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done

  return 1
}

# Return the path to the venv's Python executable.
#
# The script targets Unix-like environments, but keeping these paths centralized
# makes future Windows/Git-Bash support easier if needed.
venv_python_path() {
  printf '%s\n' "$ROOT_DIR/.venv/bin/python"
}

venv_pip_path() {
  printf '%s\n' "$ROOT_DIR/.venv/bin/pip"
}

venv_markitdown_path() {
  printf '%s\n' "$ROOT_DIR/.venv/bin/markitdown"
}

# -----------------------------------------------------------------------------
# MarkItDown setup
#
# MarkItDown is optional. When requested, it is installed into a project-local
# virtual environment:
#
#   .venv/
#
# This avoids polluting the user's global Python environment and gives ctxclip a
# stable executable path that can be passed to:
#
#   ctxclip --markitdown --markitdown-bin ".venv/bin/markitdown"
# -----------------------------------------------------------------------------

install_markitdown() {
  local python
  local log_file
  local venv_dir
  local venv_python
  local venv_pip
  local markitdown_bin

  python="$(choose_python)" || die "Python 3.10+ is required for MarkItDown setup"

  venv_dir="$ROOT_DIR/.venv"
  venv_python="$(venv_python_path)"
  venv_pip="$(venv_pip_path)"
  markitdown_bin="$(venv_markitdown_path)"

  log_file="$(mktemp "${TMPDIR:-/tmp}/ctxclip-markitdown-install.XXXXXX")"

  step "Preparing MarkItDown"
  note "Python: $("$python" --version 2>&1)"
  note "Virtualenv: $venv_dir"

  # Creating the venv is idempotent. If it already exists, Python reuses or
  # updates it instead of forcing the user to delete it manually.
  "$python" -m venv "$venv_dir"

  run_with_log "$log_file" "$venv_python" -m pip install --upgrade pip \
    || {
      rm -f "$log_file"
      die "could not upgrade pip"
    }
  ok "pip is current"

  run_with_log "$log_file" "$venv_pip" install --upgrade 'markitdown[all]' \
    || {
      rm -f "$log_file"
      die "could not install markitdown[all]"
    }
  ok "markitdown[all] installed"

  "$markitdown_bin" --version >/dev/null 2>&1 \
    || {
      rm -f "$log_file"
      die "markitdown installed but the CLI did not start"
    }

  ok "MarkItDown CLI ready: $("$markitdown_bin" --version)"

  rm -f "$log_file"
}

# -----------------------------------------------------------------------------
# Build and install
# -----------------------------------------------------------------------------

build_binary() {
  step "Building ctxclip"
  note "Profile: $PROFILE"

  if [[ "$PROFILE" == "release" ]]; then
    cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"
    BIN="$ROOT_DIR/target/release/ctxclip"
  else
    cargo build --manifest-path "$ROOT_DIR/Cargo.toml"
    BIN="$ROOT_DIR/target/debug/ctxclip"
  fi

  [[ -x "$BIN" ]] || die "build finished but binary was not found at $BIN"

  ok "built $BIN"
}

install_binary() {
  local bin="$1"

  step "Installing binary"
  note "Target: $INSTALL_DIR/ctxclip"

  mkdir -p "$INSTALL_DIR"
  install -m 755 "$bin" "$INSTALL_DIR/ctxclip"

  ok "installed $INSTALL_DIR/ctxclip"
}

# -----------------------------------------------------------------------------
# Verification and final hints
# -----------------------------------------------------------------------------

verify_install() {
  step "Verifying install"

  "$INSTALL_DIR/ctxclip" --version

  case ":$PATH:" in
    *":$INSTALL_DIR:"*)
      ok "$INSTALL_DIR is already on PATH"
      ;;
    *)
      warn "$INSTALL_DIR is not on PATH"
      say
      say "${BOLD}Add it for this shell:${RESET}"
      say "    export PATH=\"$INSTALL_DIR:\$PATH\""
      say
      say "${BOLD}Add it permanently:${RESET}"

      # Most macOS users run zsh now. Keep the suggestion simple and explicit.
      # Users on bash/fish can adapt this line easily.
      say "    echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> ~/.zshrc"
      ;;
  esac
}

finish() {
  say
  say "${BOLD}${GREEN}ctxclip installed${RESET}"
  say

  field "Binary" "$INSTALL_DIR/ctxclip"
  field "Try" "ctxclip --dry-run"

  if [[ "$WITH_MARKITDOWN" -eq 1 ]]; then
    field "Docs" "ctxclip --markitdown --markitdown-bin \"$(venv_markitdown_path)\""
  fi

  say
}

# -----------------------------------------------------------------------------
# Main flow
#
# Keep the actual execution path short and readable. All detail lives in named
# functions above.
# -----------------------------------------------------------------------------

parse_args "$@"
header

step "Checking toolchain"
need_cmd cargo
ok "cargo found: $(cargo --version)"

build_binary
install_binary "$BIN"

if [[ "$WITH_MARKITDOWN" -eq 1 ]]; then
  install_markitdown
fi

verify_install
finish