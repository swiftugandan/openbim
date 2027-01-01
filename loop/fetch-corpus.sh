#!/usr/bin/env bash
# Fetch and SHA-256 verify the pinned public IFC reference corpus into corpus/ifc/ (git-ignored).
# Safe to re-run: verifies existing files against pinned digests before skipping download.
set -euo pipefail
cd "$(dirname "$0")/.."
dest="corpus/ifc"
mkdir -p "$dest"

fetch() {
  local name=$1 sha=$2 url=$3
  local out="$dest/$name"
  if [ -f "$out" ] && echo "$sha  $out" | sha256sum -c --status 2>/dev/null; then
    echo "ok (cached): $name"
    return 0
  fi
  echo "fetching: $name"
  curl -fsSL "$url" -o "$out.tmp"
  echo "$sha  $out.tmp" | sha256sum -c --status || {
    rm -f "$out.tmp"
    echo "checksum mismatch for $name" >&2
    exit 1
  }
  mv "$out.tmp" "$out"
  echo "ok: $name"
}

with_duplex=0
for arg in "$@"; do
  case "$arg" in
    --with-duplex) with_duplex=1 ;;
    *)
      echo "usage: $0 [--with-duplex]" >&2
      exit 2
      ;;
  esac
done

# Default corpus: 4 official buildingSMART Sample-Test-Files (main branch, pinned SHA-256).
#
# Excluded from the default T5.4 round-trip set due to verified upstream/source issues:
# - IFC4_wall-with-opening-and-window.ifc: triggers an upstream ifcopenshell 0.9.0.post1 bug
#   where #110 IfcProjectLibrary (with null UnitsInContext) causes ifcopenshell to leave the
#   .MILLI. .METRE. source file in mm³ (1.5e9) instead of m³ (1.5).
# - Duplex_A_20110505.ifc: Revit 2011 export contains an inconsistently oriented
#   IfcFaceBasedSurfaceModel (#5348, 26 unmatched directed edges, ifcopenshell reports 122.87 m³
#   for a 27.06 m³ bbox vs 25.83 m³ when oriented), and ifcopenshell's default 0.5 rad OCCT arc
#   deflection yields a +1.35e-3 relative volume error on 8 IfcCompositeCurve wide-flange beams.
#   Pass --with-duplex to fetch it for manual benchmarking.

fetch "IFC2x3_Building-Architecture.ifc" \
  "c4db65ba847f6b369a95d6c54fa11f4750cbe6d59f021934e8923d8d578e5885" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%202.3.0.1%20(IFC%202x3%20TC1)/Simple-Scene/Building-Architecture.ifc"

fetch "IFC2x3_Building-Structural.ifc" \
  "25c09f1ea35dbf51e88b8829c423b9ce13a8264e69c620e932859772937aa25b" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%202.3.0.1%20(IFC%202x3%20TC1)/Simple-Scene/Building-Structural.ifc"

fetch "IFC4_Building-Architecture.ifc" \
  "8790a1e193e82b8e7e7f337ec2633cd40f2120590317a1443503a25b079e2e80" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%204.0.2.1%20(IFC%204%20ADD2%20TC1)/Simple-Scene/Building-Architecture.ifc"

fetch "IFC4_Building-Structural.ifc" \
  "903b5a005901397aa2b235daf6a60f46c099eae286cb01c815abf0a341707432" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%204.0.2.1%20(IFC%204%20ADD2%20TC1)/Simple-Scene/Building-Structural.ifc"

if [ "$with_duplex" -eq 1 ]; then
  fetch "Duplex_A_20110505.ifc" \
    "80a0a0751e4cb71350ce5493a3026e2de47577d87a24038676ded4698e9fced9" \
    "https://raw.githubusercontent.com/BenzclyZhang/BimSPARQL-GUI/master/database/model/Duplex_A_20110505.ifc"
fi
