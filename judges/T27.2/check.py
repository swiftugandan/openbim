"""End-to-end verification oracle for T27.2:
1. Exit 2 on invalid/duplicate/unknown branch names and self-merge.
2. Branch creation, alphabetical listing (`*` active marker + `--json`), and checkout isolation
   across `main`, `arch`, and `struct`.
3. `bim merge <dir> <branch> --review --json` reporting entity, geometry, clash, violation, and
   GeometryDiagnostic deltas (including a deliberate cross-branch clash) WITHOUT mutating active
   branch (`bim hash` unchanged!), returning exit 1 on introduced issues and exit 0 on clean merge.
4. Merging divergent `arch` and `struct` branches in opposite orders yields identical `content_hash`.
5. Live branch sync isolation over `bim sync serve` / `bim sync --branch`: pushes to `arch` and
   `struct` never leak into `main`, and two synced peers merging both branches converge identically.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path


def fail(msg: str) -> None:
    print(f"T27.2 FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run_bim(bim: str, args: list[str], *, ok=(0,)) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run([bim, *args], capture_output=True, text=True, timeout=30)
    if proc.returncode not in ok:
        fail(
            f"bim {' '.join(args)} exited {proc.returncode} (expected {ok})\n"
            f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc


def apply_ops(bim: str, proj: Path, ops: list[dict], tmp: Path, name: str) -> None:
    p = tmp / name
    p.write_text(json.dumps({"schema": 4, "ops": ops}), encoding="utf-8")
    run_bim(bim, ["apply", str(proj), str(p)])


def bim_hash(bim: str, proj: Path) -> str:
    return run_bim(bim, ["hash", str(proj)]).stdout.strip()


def bim_entities(bim: str, proj: Path) -> set[str]:
    data = json.loads(run_bim(bim, ["list", str(proj), "--json"]).stdout)
    return {e["id"] for e in data["entities"]}


class ServerProc:
    def __init__(self, bim: str, proj: Path):
        self.proc = subprocess.Popen(
            [bim, "sync", "serve", str(proj), "--port", "0"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        assert self.proc.stdout is not None
        line = self.proc.stdout.readline().strip()
        if not line.startswith("listening "):
            stderr = self.proc.stderr.read() if self.proc.stderr else ""
            self.close()
            fail(f"server did not announce port: got {line!r}, stderr={stderr!r}")
        self.port = int(line.split()[1])

    def close(self) -> None:
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def base_ops() -> list[dict]:
    return [
        {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground"}},
        {"op": "create", "id": "L2", "kind": "Level", "props": {"elevation": 3.0, "name": "First"}},
        {"op": "create", "id": "M1", "kind": "Material", "props": {"name": "Concrete"}},
        {
            "op": "create",
            "id": "WT1",
            "kind": "WallType",
            "props": {
                "layer_thickness": [0.2],
                "layer_material": [{"ref": "M1"}],
                "layer_role": ["core"],
            },
        },
        {
            "op": "create",
            "id": "W1",
            "kind": "Wall",
            "props": {
                "level": {"ref": "L1"},
                "type": {"ref": "WT1"},
                "x1": 0.0,
                "y1": 0.0,
                "x2": 6.0,
                "y2": 0.0,
                "height": 3.0,
            },
        },
    ]


def test_errors_and_validation(bim: str, tmp: Path) -> None:
    print("  - invalid/duplicate/unknown branch names & self-merge exit 2")
    proj = tmp / "err_proj"
    run_bim(bim, ["init", str(proj)])
    apply_ops(bim, proj, base_ops(), tmp, "err_base.json")

    for bad in ["", "a b", "/arch", "arch/", "a..b", "a//b", ".dot", "-dash"]:
        run_bim(bim, ["branch", str(proj), bad], ok=(2,))

    # Duplicate implicit main
    run_bim(bim, ["branch", str(proj), "main"], ok=(2,))

    # Create arch, then duplicate arch
    run_bim(bim, ["branch", str(proj), "arch"])
    run_bim(bim, ["branch", str(proj), "arch"], ok=(2,))

    # Unknown branch on checkout and merge
    run_bim(bim, ["checkout", str(proj), "does-not-exist"], ok=(2,))
    run_bim(bim, ["merge", str(proj), "does-not-exist"], ok=(2,))
    run_bim(bim, ["merge", str(proj), "does-not-exist", "--review", "--json"], ok=(2,))

    # Self-merge on main and on arch
    run_bim(bim, ["merge", str(proj), "main"], ok=(2,))
    run_bim(bim, ["checkout", str(proj), "arch"])
    run_bim(bim, ["merge", str(proj), "arch"], ok=(2,))


def test_branch_checkout_and_semantic_review(bim: str, tmp: Path) -> None:
    print("  - branch listing, checkout isolation, and 3-way semantic --review --json")
    proj = tmp / "rev_proj"
    run_bim(bim, ["init", str(proj)])
    apply_ops(bim, proj, base_ops(), tmp, "rev_base.json")
    main_hash = bim_hash(bim, proj)
    main_commit = run_bim(bim, ["commit", str(proj), "-m", "base"]).stdout.strip()
    assert len(main_commit) == 16

    run_bim(bim, ["branch", str(proj), "struct"])
    run_bim(bim, ["branch", str(proj), "arch"])

    # Alphabetical listing with '*' active marker
    lines = run_bim(bim, ["branch", str(proj)]).stdout.splitlines()
    if lines != ["  arch", "* main", "  struct"]:
        fail(f"unexpected branch list output: {lines}")

    branch_json = json.loads(run_bim(bim, ["branch", str(proj), "--json"]).stdout)
    if [b["name"] for b in branch_json] != ["arch", "main", "struct"]:
        fail(f"unexpected JSON branch list: {branch_json}")
    if [b["active"] for b in branch_json] != [False, True, False]:
        fail(f"unexpected active flags in JSON branch list: {branch_json}")

    # Branch arch: add W_arch (intersects (2, 2)) + narrow door D_narrow (code violation)
    # + O_tall opening exceeding host wall height (GeometryDiagnostic).
    run_bim(bim, ["checkout", str(proj), "arch"])
    apply_ops(
        bim,
        proj,
        [
            {
                "op": "create",
                "id": "W_arch",
                "kind": "Wall",
                "props": {
                    "level": {"ref": "L1"},
                    "type": {"ref": "WT1"},
                    "x1": 0.0,
                    "y1": 2.0,
                    "x2": 6.0,
                    "y2": 2.0,
                    "height": 3.0,
                },
            },
            {
                "op": "create",
                "id": "D_narrow",
                "kind": "Opening",
                "props": {
                    "host": {"ref": "W1"},
                    "kind": "door",
                    "offset": 1.0,
                    "width": 0.65,
                    "sill": 0.0,
                    "height": 2.1,
                },
            },
            {
                "op": "create",
                "id": "O_tall",
                "kind": "Opening",
                "props": {
                    "host": {"ref": "W1"},
                    "kind": "window",
                    "offset": 3.0,
                    "width": 1.0,
                    "sill": 1.0,
                    "height": 2.8,
                },
            },
        ],
        tmp,
        "arch_edits.json",
    )
    arch_entities = bim_entities(bim, proj)
    if not {"W_arch", "D_narrow", "O_tall"}.issubset(arch_entities):
        fail(f"missing arch entities on arch branch: {arch_entities}")

    # Checkout struct: verify arch changes are completely absent!
    run_bim(bim, ["checkout", str(proj), "struct"])
    struct_entities = bim_entities(bim, proj)
    for absent in ("W_arch", "D_narrow", "O_tall"):
        if absent in struct_entities:
            fail(f"arch entity {absent} leaked onto struct branch")

    # Add C_clash on struct right at (2.0, 2.0) so it clashes with W_arch across branches!
    apply_ops(
        bim,
        proj,
        [
            {
                "op": "create",
                "id": "C_clash",
                "kind": "Column",
                "props": {
                    "x": 2.0,
                    "y": 2.0,
                    "base": {"ref": "L1"},
                    "top": {"ref": "L2"},
                    "section_b": 0.5,
                    "section_h": 0.5,
                },
            },
        ],
        tmp,
        "struct_edits.json",
    )

    # Checkout main: verify neither arch nor struct changes leaked onto main!
    run_bim(bim, ["checkout", str(proj), "main"])
    if bim_hash(bim, proj) != main_hash:
        fail("main hash changed after isolated edits on arch/struct")
    main_entities = bim_entities(bim, proj)
    for absent in ("W_arch", "D_narrow", "O_tall", "C_clash"):
        if absent in main_entities:
            fail(f"branch entity {absent} leaked onto main")

    # Review merging arch into main: MUST report entity, geometry, violation, and diagnostic deltas,
    # exit 1 (violations/diagnostics introduced), and NOT mutate main!
    arch_rev = run_bim(bim, ["merge", str(proj), "arch", "--review", "--json"], ok=(1,))
    report = json.loads(arch_rev.stdout)
    if bim_hash(bim, proj) != main_hash:
        fail("--review mutated main content_hash!")
    if report["clean"] is not False:
        fail(f"expected clean=false for arch review: {report}")
    if set(report["entity_delta"]["added"]) != {"D_narrow", "O_tall", "W_arch"}:
        fail(f"unexpected entity_delta.added: {report['entity_delta']}")
    if report["geometry_delta"]["solids_delta"] <= 0:
        fail(f"expected positive solids_delta: {report['geometry_delta']}")
    if report["geometry_delta"]["volume_delta"] <= 0:
        fail(f"expected positive volume_delta: {report['geometry_delta']}")
    if not report["violation_delta"]["new"]:
        fail(f"expected new code violations for narrow door: {report['violation_delta']}")
    if not report["diagnostic_delta"]["new"]:
        fail(f"expected new GeometryDiagnostics for O_tall: {report['diagnostic_delta']}")

    # Review merging struct into main: clean merge (no clash with W1 alone!), exit 0, no mutation!
    struct_clean = run_bim(bim, ["merge", str(proj), "struct", "--review", "--json"], ok=(0,))
    srep = json.loads(struct_clean.stdout)
    if bim_hash(bim, proj) != main_hash:
        fail("struct --review mutated main content_hash!")
    if srep["clean"] is not True or srep["entity_delta"]["added"] != ["C_clash"]:
        fail(f"unexpected clean struct review report: {srep}")

    # Merge arch into main; now reviewing struct MUST detect the deliberate cross-branch hard clash!
    run_bim(bim, ["merge", str(proj), "arch"])
    main_after_arch_hash = bim_hash(bim, proj)
    cross_rev = run_bim(bim, ["merge", str(proj), "struct", "--review", "--json"], ok=(1,))
    crep = json.loads(cross_rev.stdout)
    if bim_hash(bim, proj) != main_after_arch_hash:
        fail("cross-branch --review mutated main content_hash!")
    new_hard = crep["clash_delta"]["new_hard"]
    if not any({c["a"], c["b"]} == {"C_clash", "W_arch"} for c in new_hard):
        fail(f"expected cross-branch hard clash (C_clash, W_arch), got: {crep['clash_delta']}")


def test_deterministic_convergence_and_live_branch_sync(bim: str, tmp: Path) -> None:
    print("  - live BIMS branch isolation & deterministic convergence across two synced peers")
    srv = tmp / "srv"
    peer_a = tmp / "peer_a"
    peer_b = tmp / "peer_b"
    for d in (srv, peer_a, peer_b):
        run_bim(bim, ["init", str(d)])
    apply_ops(bim, srv, base_ops(), tmp, "srv_base.json")
    srv_main_hash = bim_hash(bim, srv)

    with ServerProc(bim, srv) as s:
        url = f"ws://127.0.0.1:{s.port}"

        # Both peers clone main from server.
        run_bim(bim, ["sync", str(peer_a), url])
        run_bim(bim, ["sync", str(peer_b), url])
        if bim_hash(bim, peer_a) != srv_main_hash or bim_hash(bim, peer_b) != srv_main_hash:
            fail("peers did not match server main after initial sync")

        # Peer A creates branch arch, adds W_a (and updates W1 height to 3.4), pushes --branch arch.
        run_bim(bim, ["branch", str(peer_a), "arch"])
        run_bim(bim, ["checkout", str(peer_a), "arch"])
        apply_ops(
            bim,
            peer_a,
            [
                {
                    "op": "create",
                    "id": "W_a",
                    "kind": "Wall",
                    "props": {
                        "level": {"ref": "L1"},
                        "type": {"ref": "WT1"},
                        "x1": 0.0,
                        "y1": 4.0,
                        "x2": 4.0,
                        "y2": 4.0,
                        "height": 3.0,
                    },
                },
                {"op": "set", "id": "W1", "key": "height", "value": 3.4},
            ],
            tmp,
            "peer_a_arch.json",
        )
        peer_a_arch_hash = bim_hash(bim, peer_a)
        run_bim(bim, ["sync", str(peer_a), url, "--branch", "arch"])

        # Server main must NOT have W_a!
        if bim_hash(bim, srv) != srv_main_hash or "W_a" in bim_entities(bim, srv):
            fail("pushing --branch arch leaked into server main!")

        # Peer B creates branch struct, adds C_b, pushes --branch struct.
        run_bim(bim, ["branch", str(peer_b), "struct"])
        run_bim(bim, ["checkout", str(peer_b), "struct"])
        apply_ops(
            bim,
            peer_b,
            [
                {
                    "op": "create",
                    "id": "C_b",
                    "kind": "Column",
                    "props": {
                        "x": 5.0,
                        "y": 5.0,
                        "base": {"ref": "L1"},
                        "top": {"ref": "L2"},
                        "section_b": 0.4,
                        "section_h": 0.4,
                    },
                },
                {"op": "set", "id": "W1", "key": "height", "value": 3.2},
            ],
            tmp,
            "peer_b_struct.json",
        )
        peer_b_struct_hash = bim_hash(bim, peer_b)
        run_bim(bim, ["sync", str(peer_b), url, "--branch", "struct"])

        # Server main must STILL be completely untouched!
        if bim_hash(bim, srv) != srv_main_hash:
            fail("pushing --branch struct leaked into server main!")

        # Peer A pulls --branch struct; Peer B pulls --branch arch.
        run_bim(bim, ["sync", str(peer_a), url, "--branch", "struct"])
        run_bim(bim, ["sync", str(peer_b), url, "--branch", "arch"])

        # Check exact branch replication on Peer B before merging.
        run_bim(bim, ["checkout", str(peer_b), "arch"])
        if bim_hash(bim, peer_b) != peer_a_arch_hash:
            fail("Peer B arch branch did not match Peer A arch branch after sync")
        run_bim(bim, ["checkout", str(peer_b), "struct"])
        if bim_hash(bim, peer_b) != peer_b_struct_hash:
            fail("Peer B struct branch changed unexpectedly")

        # Merge in OPPOSITE ORDERS on Peer A (arch -> struct) and Peer B (struct -> arch).
        run_bim(bim, ["checkout", str(peer_a), "main"])
        run_bim(bim, ["merge", str(peer_a), "arch"])
        run_bim(bim, ["merge", str(peer_a), "struct"])

        run_bim(bim, ["checkout", str(peer_b), "main"])
        run_bim(bim, ["merge", str(peer_b), "struct"])
        run_bim(bim, ["merge", str(peer_b), "arch"])

        hash_a = bim_hash(bim, peer_a)
        hash_b = bim_hash(bim, peer_b)
        if hash_a != hash_b:
            fail(f"divergent merge order failed to converge: peer_a={hash_a}, peer_b={hash_b}")
        for ent in ("W_a", "C_b", "W1"):
            if ent not in bim_entities(bim, peer_a):
                fail(f"merged document missing {ent}")

        # Sync main from both peers to server -> all three converge identically.
        run_bim(bim, ["sync", str(peer_a), url])
        run_bim(bim, ["sync", str(peer_b), url])
        if bim_hash(bim, srv) != hash_a:
            fail(f"server main did not converge: srv={bim_hash(bim, srv)}, expected={hash_a}")


def main() -> None:
    if len(sys.argv) != 2:
        fail("usage: check.py <path-to-bim>")
    bim = sys.argv[1]
    with tempfile.TemporaryDirectory(prefix="openbim-t27-2-") as td:
        tmp = Path(td)
        test_errors_and_validation(bim, tmp)
        test_branch_checkout_and_semantic_review(bim, tmp)
        test_deterministic_convergence_and_live_branch_sync(bim, tmp)
    print("  - all T27.2 oracle checks passed")


if __name__ == "__main__":
    main()
