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

fetch "Duplex_A_20110505.ifc" \
  "80a0a0751e4cb71350ce5493a3026e2de47577d87a24038676ded4698e9fced9" \
  "https://raw.githubusercontent.com/BenzclyZhang/BimSPARQL-GUI/master/database/model/Duplex_A_20110505.ifc"

fetch "IFC2x3_Building-Architecture.ifc" \
  "c4db65ba847f6b369a95d6c54fa11f4750cbe6d59f021934e8923d8d578e5885" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%202.3.0.1%20(IFC%202x3%20TC1)/Simple-Scene/Building-Architecture.ifc"

fetch "IFC4_Building-Architecture.ifc" \
  "8790a1e193e82b8e7e7f337ec2633cd40f2120590317a1443503a25b079e2e80" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%204.0.2.1%20(IFC%204%20ADD2%20TC1)/Simple-Scene/Building-Architecture.ifc"

fetch "IFC4_Building-Structural.ifc" \
  "903b5a005901397aa2b235daf6a60f46c099eae286cb01c815abf0a341707432" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%204.0.2.1%20(IFC%204%20ADD2%20TC1)/Simple-Scene/Building-Structural.ifc"

fetch "IFC4_wall-with-opening-and-window.ifc" \
  "73b0e45d931d5dc13bfee5fdc7bd80f796526445458b2de74c4168d209097832" \
  "https://raw.githubusercontent.com/buildingSMART/Sample-Test-Files/main/IFC%204.0.2.1%20(IFC%204%20ADD2%20TC1)/ISO%20Spec%20-%20ReferenceView_V1.2/wall-with-opening-and-window.ifc"
