#!/usr/bin/env bash
# Register this Mac as a GitHub Actions self-hosted runner for Sway007/sim-demo and start it.
#
# Usage:
#   1. Get a registration token: https://github.com/Sway007/sim-demo/settings/actions/runners/new
#      (the token is the value after --token in the "Configure" step; valid for 1 hour)
#   2. RUNNER_TOKEN=<token> ./scripts/setup-mac-runner.sh
#
# The runner only makes outbound connections to GitHub. Stop it with Ctrl+C.
# Run it again later (no token needed) to start the already-registered runner.
set -euo pipefail

REPO_URL="https://github.com/Sway007/sim-demo"
DIR="${RUNNER_DIR:-$HOME/actions-runner-sim-demo}"
NAME="${RUNNER_NAME:-$(scutil --get LocalHostName 2>/dev/null || hostname -s)-sim-demo}"

[[ "$(uname -s)" == "Darwin" ]] || { echo "This script is for macOS."; exit 1; }
case "$(uname -m)" in
  arm64)  ARCH=osx-arm64 ;;
  x86_64) ARCH=osx-x64 ;;
  *) echo "Unsupported arch $(uname -m)"; exit 1 ;;
esac

# Build tools the CI needs.
xcode-select -p >/dev/null 2>&1 || { echo "Installing Xcode Command Line Tools; re-run this script when done."; xcode-select --install; exit 1; }
command -v cmake >/dev/null || { command -v brew >/dev/null && brew install cmake || echo "WARN: install cmake (brew install cmake)"; }

mkdir -p "$DIR" && cd "$DIR"

if [[ ! -f .runner ]]; then
  : "${RUNNER_TOKEN:?Set RUNNER_TOKEN (see the usage at the top of this script)}"
  if [[ ! -x ./config.sh ]]; then
    VER="${RUNNER_VERSION:-$(curl -fsSL https://api.github.com/repos/actions/runner/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')}"
    [[ -n "$VER" ]] || { echo "Could not detect the runner version; set RUNNER_VERSION, e.g. RUNNER_VERSION=2.330.0"; exit 1; }
    echo "Downloading actions runner v$VER ($ARCH)…"
    curl -fsSL -o runner.tgz "https://github.com/actions/runner/releases/download/v${VER}/actions-runner-${ARCH}-${VER}.tar.gz"
    tar xzf runner.tgz && rm runner.tgz
  fi
  ./config.sh --unattended --url "$REPO_URL" --token "$RUNNER_TOKEN" --name "$NAME" --replace
fi

echo "Runner '$NAME' starting in $DIR (Ctrl+C to stop)…"
exec ./run.sh
