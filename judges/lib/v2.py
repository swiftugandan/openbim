"""Shared helpers for the v2 external-oracle judges (T9.x): run `bim`, read glTF exports, build manifold3d solids.

Import with: sys.path.insert(0, <judges/lib>); import v2
"""
import base64
import json
import os
import subprocess
import sys
import tempfile

import manifold3d as mf
import numpy as np
import trimesh


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


class Bim:
    def __init__(self, bim, timeout=180):
        self.bim = bim
        self.timeout = timeout
        self.tmp = tempfile.mkdtemp(prefix="judge-v2-")

    def run(self, args, ok=(0,), what=None):
        try:
            r = subprocess.run([self.bim] + [str(a) for a in args], capture_output=True, text=True, timeout=self.timeout)
        except subprocess.TimeoutExpired:
            fail(f"bim {' '.join(map(str, args))} timed out")
        if r.returncode not in ok:
            fail(f"{what or 'bim ' + ' '.join(map(str, args))} exited {r.returncode} (want {list(ok)}): {r.stderr.strip()[:500]}")
        return r

    def project(self, name):
        d = os.path.join(self.tmp, name)
        self.run(["init", d])
        return d

    def apply(self, d, ops, name="ops.json", ok=(0,)):
        p = os.path.join(self.tmp, f"{os.path.basename(d)}-{name}")
        with open(p, "w") as f:
            json.dump(ops, f)
        return self.run(["apply", d, p], ok=ok, what=f"bim apply {name}")

    def json(self, args, ok=(0,)):
        r = self.run(args + ["--json"], ok=ok)
        try:
            return json.loads(r.stdout)
        except json.JSONDecodeError as e:
            fail(f"bim {' '.join(map(str, args))} --json is not one JSON document: {e}")

    def show(self, d, eid):
        return self.json(["show", d, eid])

    def export_gltf(self, d, name="m"):
        p = os.path.join(self.tmp, f"{os.path.basename(d)}-{name}.gltf")
        self.run(["export", d, "--format", "gltf", "--out", p])
        return load_gltf(p)


def create(eid, kind, props):
    return {"op": "create", "id": eid, "kind": kind, "props": props}


def ref(x):
    return {"ref": x}


def ops_doc(*ops, schema=3):
    return {"schema": schema, "ops": list(ops)}


# ------------------------------------------------------------------ glTF
COMP = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
NCOMP = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


def _accessor(g, bufs, idx):
    acc = g["accessors"][idx]
    bv = g["bufferViews"][acc["bufferView"]]
    dt = np.dtype(COMP[acc["componentType"]])
    n = NCOMP[acc["type"]]
    start = bv.get("byteOffset", 0) + acc.get("byteOffset", 0)
    stride = bv.get("byteStride", 0) or dt.itemsize * n
    buf = bufs[bv["buffer"]]
    out = np.empty((acc["count"], n), dtype=np.float64)
    for i in range(acc["count"]):
        out[i] = np.frombuffer(buf, dtype=dt, count=n, offset=start + i * stride)
    return out


def _trs(node):
    if "matrix" in node:
        return np.array(node["matrix"], dtype=float).reshape(4, 4).T
    t = np.array(node.get("translation", [0, 0, 0]), float)
    x, y, z, w = node.get("rotation", [0, 0, 0, 1])
    r = np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                  [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                  [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]])
    m = np.eye(4)
    m[:3, :3] = r @ np.diag(node.get("scale", [1, 1, 1]))
    m[:3, 3] = t
    return m


class Prim:
    def __init__(self, v, f, mat):
        self.v, self.f, self.mat = v, f, mat  # model-frame z-up vertices, faces, material dict


class Scene:
    """{entity id: [Prim, ...]} with z-up model coordinates (glTF y-up (x, z, -y) undone)."""

    def __init__(self, ents, kinds):
        self.ents, self.kinds = ents, kinds

    def need(self, *ids):
        for i in ids:
            if i not in self.ents:
                fail(f"glTF export has no mesh node with extras.id == {i!r} (have {sorted(self.ents)})")
        return [self.ents[i] for i in ids]

    def verts(self, eid):
        return np.vstack([p.v for p in self.need(eid)[0]])

    def bbox(self, eid):
        v = self.verts(eid)
        return v.min(axis=0), v.max(axis=0)


# spec/cli.md: glTF(x, y, z) = model(x, z, -y), so model = (gx, -gz, gy).


def load_gltf(path):
    with open(path) as f:
        g = json.load(f)
    bufs = []
    for b in g.get("buffers", []):
        uri = b.get("uri", "")
        if not uri.startswith("data:"):
            fail("glTF buffers must be embedded data: URIs")
        bufs.append(base64.b64decode(uri.split(",", 1)[1]))
    mats = g.get("materials", [])
    ents, kinds = {}, {}

    def material(i):
        if i is None or i >= len(mats):
            return {"base": [0.8, 0.8, 0.8, 1.0], "rough": 1.0, "metal": 1.0, "trans": 0.0, "idx": -1}
        m = mats[i]
        pbr = m.get("pbrMetallicRoughness", {})
        tr = (m.get("extensions") or {}).get("KHR_materials_transmission", {}).get("transmissionFactor", 0.0)
        return {"base": pbr.get("baseColorFactor", [1, 1, 1, 1]), "rough": pbr.get("roughnessFactor", 1.0),
                "metal": pbr.get("metallicFactor", 1.0), "trans": tr, "idx": i}

    def visit(ni, parent):
        node = g["nodes"][ni]
        m = parent @ _trs(node)
        if "mesh" in node:
            ex = node.get("extras") or {}
            eid = ex.get("id")
            if eid is not None:
                prims = []
                for pr in g["meshes"][node["mesh"]]["primitives"]:
                    pos = _accessor(g, bufs, pr["attributes"]["POSITION"])
                    idx = (_accessor(g, bufs, pr["indices"]).astype(np.int64).reshape(-1, 3) if "indices" in pr
                           else np.arange(len(pos)).reshape(-1, 3))
                    w = (m @ np.c_[pos, np.ones(len(pos))].T).T[:, :3]
                    prims.append(Prim(np.c_[w[:, 0], -w[:, 2], w[:, 1]], idx, material(pr.get("material"))))
                ents[eid] = prims
                kinds[eid] = ex.get("kind")
        for c in node.get("children", []):
            visit(c, m)

    for r in g["scenes"][g.get("scene", 0)]["nodes"]:
        visit(r, np.eye(4))
    return Scene(ents, kinds)


# ------------------------------------------------------------------ geometry
def components(p):
    """Connected components of a primitive as trimesh objects. Prefer the exporter's own vertex sharing
    (so touching parts stay separate solids); fall back to welding coincident vertices for flat-shaded exports."""
    raw = trimesh.Trimesh(vertices=p.v, faces=p.f, process=False)
    parts = raw.split(only_watertight=False)
    if parts and all(c.is_watertight for c in parts):
        return list(parts)
    tm = trimesh.Trimesh(vertices=p.v, faces=p.f, process=True)
    tm.merge_vertices(digits_vertex=6)
    tm.remove_unreferenced_vertices()
    return list(tm.split(only_watertight=False))


def assert_closed(eid, prims, min_vol=1e-9):
    """Every connected component of every primitive is a watertight, consistently wound, outward solid."""
    n = 0
    for p in prims:
        for c in components(p):
            n += 1
            if not c.is_watertight:
                fail(f"{eid}: a sub-mesh ({len(c.faces)} tris) is not watertight")
            if not c.is_winding_consistent:
                fail(f"{eid}: a sub-mesh has inconsistent winding")
            if c.volume <= min_vol:
                fail(f"{eid}: a sub-mesh has non-positive volume {c.volume} (inward-facing or degenerate)")
            man = to_manifold(c)
            if man.status() != mf.Error.NoError:
                fail(f"{eid}: sub-mesh is not a valid 2-manifold ({man.status()})")
    if n == 0:
        fail(f"{eid}: mesh is empty")
    return n


def to_manifold(tm):
    return mf.Manifold(mf.Mesh64(vert_properties=np.ascontiguousarray(tm.vertices, dtype=np.float64),
                                 tri_verts=np.ascontiguousarray(tm.faces, dtype=np.uint64)))


def solid(prims):
    """Union manifold of every component of the given primitives."""
    out = None
    for p in prims:
        for c in components(p):
            m = to_manifold(c)
            out = m if out is None else out + m
    if out is None:
        fail("empty mesh")
    return out


def volume(prims):
    return sum(c.volume for p in prims for c in components(p))


def isect_vol(a, b):
    """Volume of the intersection of two manifolds (manifold3d: `^` is intersection)."""
    return (a ^ b).volume()


def close(got, want, rel, what, abs_tol=1e-12):
    if not isinstance(got, (int, float)) or isinstance(got, bool):
        fail(f"{what}: expected a number, got {got!r}")
    if abs(got - want) > rel * abs(want) + abs_tol:
        fail(f"{what}: got {got!r}, want {want!r} (rel tol {rel})")


def bench_incremental(bim, n=100000, timeout=900):
    """Run `bim bench --elements n --json`; return parsed JSON. Exit 1 is tolerated (frame budget may be
    missed on CPU Lavapipe); the incremental budget is enforced by the caller separately."""
    try:
        r = subprocess.run([bim, "bench", "--elements", str(n), "--json"], capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        fail(f"bim bench --elements {n} timed out")
    if r.returncode not in (0, 1):
        fail(f"bim bench exited {r.returncode}: {r.stderr.strip()[-400:]}")
    try:
        out = json.loads(r.stdout)
    except json.JSONDecodeError:
        fail(f"bim bench --json did not print one JSON document: {r.stdout[:200]!r}")
    if out.get("elements", 0) < n:
        fail(f"bench reported elements={out.get('elements')} < {n}")
    inc = out.get("incremental_ms")
    if not isinstance(inc, (int, float)) or inc <= 0:
        fail(f"bench incremental_ms missing/non-positive: {inc!r}")
    if inc >= 50:
        fail(f"T7.5 budget regressed: incremental_ms = {inc} >= 50 on the {n}-element scene")
    return out
