#!/usr/bin/env bash
# Linuxbrew smoke for the Homebrew formula: install Homebrew into a private
# prefix (no sudo), write a local formula pointing at the farm-built Linux
# archive (file:// URL, its real sha256), install it from a local tap and run
# `brew test`. Exits non-zero on any failure.
#
#   scripts/brew-smoke.sh 0.2.0 dist/release
set -euo pipefail
cd "$(dirname "$0")/.."
VER=${1:?usage: $0 <version> <release dir>}
REL=$(cd "${2:?usage: $0 <version> <release dir>}" && pwd)
# Prefer the default prefix (/home/linuxbrew/.linuxbrew, needs passwordless
# sudo once) with the user's real HOME: Homebrew's build sandbox refuses a
# prefix that sits inside a directory it lets formulae write to (HOME, TMP).
# Fallback (farm nodes whose job user has HOME=/nonexistent): a job-local
# HOME and prefix, which installs only where Homebrew has no sandbox.
PHOME=$(getent passwd "$(id -u)" | cut -d: -f6 || true)
if sudo -n true 2>/dev/null && [ -d "$PHOME" ] && [ -w "$PHOME" ]; then
  export HOME=$PHOME
  sudo mkdir -p /home/linuxbrew && sudo chown "$(id -u):$(id -g)" /home/linuxbrew
  B=/home/linuxbrew/.linuxbrew
  # Never touch an existing Homebrew: this script is for throwaway VMs.
  [ ! -e "$B" ] || { echo "brew-smoke: $B already exists; run it on a fresh VM"; exit 1; }
else
  JOBHOME=$(mktemp -d)
  export HOME=$JOBHOME HOMEBREW_CACHE=$JOBHOME/cache HOMEBREW_LOGS=$JOBHOME/logs HOMEBREW_TEMP=$JOBHOME/tmp
  export XDG_CONFIG_HOME=$JOBHOME/.config XDG_CACHE_HOME=$JOBHOME/.cache XDG_DATA_HOME=$JOBHOME/.local/share
  mkdir -p "$HOMEBREW_TEMP" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME"
  B=$JOBHOME/brew
fi
echo "HOME=$HOME (passwd home: $PHOME) prefix=$B"
# Homebrew's own Ruby: a system Ruby with another Bundler breaks `brew test`.
export HOMEBREW_FORCE_VENDOR_RUBY=1
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1 HOMEBREW_NO_INSTALL_FROM_API=1 HOMEBREW_NO_ENV_HINTS=1
git clone -q --depth 1 https://github.com/Homebrew/brew "$B"
export PATH="$B/bin:$PATH"
brew --version
BASE_URL="file://$REL" ALLOW_MISSING=1 scripts/brew-formula.sh "$VER" "$REL/SHA256SUMS" "$REL/meshforge-local.rb"
brew tap-new --no-git local/meshforge-test
TAP=$(brew --repository local/meshforge-test)
mkdir -p "$TAP/Formula"
cp "$REL/meshforge-local.rb" "$TAP/Formula/meshforge.rb"
brew install --formula local/meshforge-test/meshforge || { echo "--- retry with --debug for a backtrace"; brew install --debug --verbose --formula local/meshforge-test/meshforge < /dev/null; }
meshforge --version
brew test local/meshforge-test/meshforge
brew audit --formula local/meshforge-test/meshforge || echo "(audit findings above are informational)"
echo "brew-smoke: install and brew test passed"
