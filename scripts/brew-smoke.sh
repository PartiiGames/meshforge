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
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1 HOMEBREW_NO_INSTALL_FROM_API=1 HOMEBREW_NO_ENV_HINTS=1
B=$(mktemp -d)/brew
git clone -q --depth 1 https://github.com/Homebrew/brew "$B"
export PATH="$B/bin:$PATH"
brew --version
BASE_URL="file://$REL" ALLOW_MISSING=1 scripts/brew-formula.sh "$VER" "$REL/SHA256SUMS" "$REL/meshforge-local.rb"
brew tap-new --no-git local/meshforge-test
TAP=$(brew --repository local/meshforge-test)
mkdir -p "$TAP/Formula"
cp "$REL/meshforge-local.rb" "$TAP/Formula/meshforge.rb"
brew install --formula local/meshforge-test/meshforge
meshforge --version
brew test local/meshforge-test/meshforge
brew audit --formula local/meshforge-test/meshforge || echo "(audit findings above are informational)"
echo "brew-smoke: install and brew test passed"
