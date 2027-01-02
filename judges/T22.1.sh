#!/usr/bin/env bash
# Verification for T22.1: Exact O((E+I) log E) Bentley–Ottmann 2D booleans,
# strict 3-stratum acyclic bim-incr DAG, HostInterfaceGraph auto-voids,
# and declarative bim clash exclusions.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

echo "[1/5] Checking clash.rs has no hardcoded kind-pair exclusion tables..."
clash_rs="$ROOT/crates/bim-model/src/clash.rs"
[ -f "$clash_rs" ] || fail "missing $clash_rs"
for forbidden in opening_host_pairs shared_port_segment_pairs is_flush_chimney_wall 'e\.kind == "Site"'; do
  if grep -Eq "$forbidden" "$clash_rs"; then
    fail "found hardcoded exclusion pattern '$forbidden' in clash.rs"
  fi
done
grep -q 'host_interface_graph' "$clash_rs" || fail "clash.rs does not consult model.host_interface_graph"
grep -q 'graph\.excludes(' "$clash_rs" || fail "clash.rs does not call graph.excludes(...)"
echo "  [ok] clash.rs reads exclusions solely from HostInterfaceGraph"

echo "[2/5] Running bim-geom tests (exact sweep2d, predicates, solid, hlr, section)..."
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-geom -q || fail "bim-geom tests failed"
echo "  [ok] bim-geom tests passed"

echo "[3/5] Verifying sub-quadratic Bentley–Ottmann scaling in release mode..."
bo_out=$(cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --release --lib \
  poly2d::tests::bentley_ottmann_non_convex_scaling_is_sub_quadratic -- --nocapture 2>&1) \
  || { echo "$bo_out" >&2; fail "Bentley–Ottmann scaling benchmark failed"; }
echo "$bo_out" | grep 'BENCH_BO' || fail "missing BENCH_BO timing line"
echo "  [ok] Bentley–Ottmann scaling exponent < 1.6 verified"

echo "[4/5] Verifying 3-stratum acyclic DAG, exact auto-voids, rigid Z-shift & foreign clashes..."
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --test host_graph_and_dag -q \
  || fail "host_graph_and_dag integration tests failed"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --test parallel_and_zshift -q \
  || fail "parallel_and_zshift tests failed"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --test parametric -q \
  || fail "parametric tests failed"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --no-default-features --lib -q \
  || fail "bim-model --no-default-features tests failed"
echo "  [ok] 3-stratum DAG, auto-voids, rigid Z-shift, parametric & no-default-features passed"

echo "[5/5] Verifying Oakridge House v4 (clash, diagnostics, validate across all 4 packs)..."
cargo build --manifest-path "$ROOT/Cargo.toml" --release -q -p bim-cli \
  || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
house="$ROOT/examples/oakridge-house"
[ -d "$house" ] || fail "missing examples/oakridge-house"

tmp=$(mktemp -d -t judge-t221-XXXXXX)
trap 'rm -rf "$tmp"' EXIT

"$bim" clash "$house" --json >"$tmp/clash.json" || fail "Oakridge House bim clash failed"
grep -q '"hard":\[\]' "$tmp/clash.json" || fail "Oakridge House has hard clashes: $(cat "$tmp/clash.json")"

"$bim" diagnostics "$house" --json >"$tmp/diag.json" || fail "Oakridge House bim diagnostics failed"
grep -q '"diagnostics":\[\]' "$tmp/diag.json" || fail "Oakridge House has geometry diagnostics: $(cat "$tmp/diag.json")"

for std in ibc eurocode uk-regs accessibility; do
  "$bim" validate "$house" --standard "$std" --json >"$tmp/val-$std.json" \
    || fail "Oakridge House bim validate --standard $std failed"
  grep -q '"violations":\[\]' "$tmp/val-$std.json" || fail "Oakridge House $std violations: $(cat "$tmp/val-$std.json")"
  grep -q '"dangling":\[\]' "$tmp/val-$std.json" || fail "Oakridge House $std dangling: $(cat "$tmp/val-$std.json")"
  grep -q '"conflicts":\[\]' "$tmp/val-$std.json" || fail "Oakridge House $std conflicts: $(cat "$tmp/val-$std.json")"
  grep -q '"geometry_diagnostics":\[\]' "$tmp/val-$std.json" || fail "Oakridge House $std geometry_diagnostics: $(cat "$tmp/val-$std.json")"
done
echo "  [ok] Oakridge House v4: 0 hard clashes, 0 diagnostics, 0 violations across 4 packs"

echo "T22.1 judge: all checks passed"
