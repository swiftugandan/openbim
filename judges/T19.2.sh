#!/usr/bin/env bash
# Verification for T19.2: Studio tabbed resizable dock (inspector-tabs + pane splitters),
# SchedulesPanel fix (space_name, tags, glazing_ratio, BOQ units), richer Struct/MEP panels
# (walls/foundations bearing checks, disconnected-port warnings skipping electricity),
# MEP authoring/routing tools (tool-port, tool-segment, route-mep), tool-paint Product.material
# parity, zero truncation at 1440px, zero overflow at 1440px & 390px, and 0 serious/critical axe-core violations.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
export CHROME_BIN="${CHROME_BIN:-/usr/bin/google-chrome-stable}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

[ -d .oracles/node/node_modules/playwright-core ] || fail "playwright-core oracle missing; run loop/setup.sh"
[ -d .oracles/node/node_modules/@axe-core/playwright ] || fail "@axe-core/playwright oracle missing; run loop/setup.sh"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
[ -d packages/bim-wasm/pkg-web ] || fail "packages/bim-wasm/pkg-web missing (run packages/bim-wasm/build.sh)"
[ -d apps/studio/dist ] || fail "apps/studio/dist missing (run npm run build -w apps/studio)"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
exec node judges/T19.2/check.mjs "$CARGO_TARGET_DIR/debug/bim" "$tmp"
