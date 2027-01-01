"""T10.1 oracle: `bim render` draws trade-package extension kinds; T7.5 incremental budget holds.
Usage: python -I render_bench.py <bim>"""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import *  # noqa: E402,F401,F403
import v2  # noqa: E402
from PIL import Image  # noqa: E402
import numpy as np  # noqa: E402


def render(b, d, name, *extra):
    out = os.path.join(b.tmp, name)
    b.run(["render", d, "--eye", "4,-5,3.5", "--target", "0,0,0.5", "--size", "192x144", "--out", out,
           "--quality", "interactive", "--no-ssao", *extra])
    return np.asarray(Image.open(out).convert("RGB"), dtype=np.int32)


def main():
    bim = sys.argv[1]
    b = Bim(bim)
    d = b.project("p")
    trade = {"package": "oracle", "version": "0.1.0", "abi": "openbim:trade@0.1.0",
             "kinds": {"oracle:Block": {"props": {"x": "num", "y": "num", "z": "num"},
                                        "geometry": {"box": {"centre": ["x", "y", "z"], "size": [1.5, 1.5, 1.5]}}}}}
    os.makedirs(os.path.join(d, "plugins", "oracle"))
    with open(os.path.join(d, "plugins", "oracle", "trade.json"), "w") as f:
        json.dump(trade, f)
    b.apply(d, ops_doc(create("L1", "Level", {"elevation": 0.0}),
                       create("S1", "Slab", {"level": ref("L1"), "boundary": [-4, -4, 4, -4, 4, 4, -4, 4], "thickness": 0.2})), name="base.json")
    a = render(b, d, "base.png")
    if a.std() < 1.0:
        fail("baseline render is blank")
    b.apply(d, ops_doc(create("X1", "oracle:Block", {"x": 0.0, "y": 0.0, "z": 0.75})), name="ext.json")
    w = render(b, d, "with.png")
    diff = int((np.abs(a - w).sum(axis=2) > 24).sum())
    if diff < 0.02 * a.shape[0] * a.shape[1]:
        fail(f"rendering with an `oracle:Block` extension entity differs from the baseline in only {diff} px: extension geometry is not drawn (Model::compile_with_kinds)")
    h = render(b, d, "hidden.png", "--hide-kinds", "oracle:Block")
    if int((np.abs(a - h).sum(axis=2) > 24).sum()) > 0.002 * a.shape[0] * a.shape[1]:
        fail("--hide-kinds oracle:Block did not remove the extension geometry")
    ids = os.path.join(b.tmp, "ids.png")
    r = b.run(["render", d, "--eye", "4,-5,3.5", "--target", "0,0,0.5", "--size", "192x144", "--ids", ids, "--pick", "96,72", "--quality", "interactive"])
    if "X1" not in r.stdout:
        fail(f"--pick at the screen centre should name the extension entity X1, printed {r.stdout!r}")
    print(f"T10.1 render check: extension kind changes {diff} px")
    out = v2.bench_incremental(bim)
    print(f"T10.1 check: bench incremental_ms={out['incremental_ms']} (< 50)")


main()
