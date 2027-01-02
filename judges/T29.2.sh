#!/usr/bin/env bash
# Verification for T29.2: OpenBIM Studio full schema-4 authoring tools, interactive Sheet Composer,
# analysis panels (energy/carbon/4D/diagnostics), phase/option/branch pickers, stateless compute
# Web Worker (no COOP/COEP), PROTOCOL_VERSION=3 wss:// in-protocol auth (401/403/CheckpointReset),
# axe-core 0 serious/critical violations, and 390px/1440px responsive layout integrity.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

[ -d packages/bim-wasm/pkg-web ] || bash packages/bim-wasm/build.sh >/dev/null || fail "bim-wasm build failed"
[ -d packages/bim-wasm/dist ] || bash packages/bim-wasm/build.sh >/dev/null || fail "bim-wasm dist missing"
[ -d apps/studio/dist ] || npm run build --workspace apps/studio >/dev/null || fail "studio build failed"

# Ensure SharedArrayBuffer is NOT used in built Studio assets.
if grep -rn "SharedArrayBuffer" apps/studio/dist/assets/*.js >/dev/null 2>&1; then
  fail "apps/studio/dist must not reference SharedArrayBuffer"
fi

[ -d .oracles/node/node_modules/playwright-core ] || fail "missing playwright-core oracle"
[ -d .oracles/node/node_modules/@axe-core/playwright ] || fail "missing @axe-core/playwright oracle"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Generate a throwaway self-signed TLS cert/key for the local wss:// test server.
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout "$tmp/key.pem" \
  -out "$tmp/cert.pem" \
  -days 1 \
  -subj "/CN=127.0.0.1" \
  -addext "subjectAltName=IP:127.0.0.1" >/dev/null 2>&1 || fail "openssl self-signed cert failed"

node judges/T29.2/judge.mjs "$PWD" "$tmp"

echo "T29.2 PASS"
