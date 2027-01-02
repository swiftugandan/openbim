"""End-to-end verification oracle for T27.1:
1. Async BIMS TLS (wss://) with ephemeral CA & server cert (and untrusted CA rejection).
2. Single in-protocol Hello { peer, token?, branch, mode, summary, horizon } auth handshake.
3. AuthError 401 (missing/invalid token) & 403 (bad branch, read-only write, out-of-discipline write)
   with zero state mutation and zero Delta/OpsBroadcast leak.
4. `bim compact <dir> [--json]`: signed Ed25519/SHA-256 checkpoint, exact content_hash invariance,
   strictly smaller doc.oplog & sync_ops, offline peer receives CheckpointReset and does NOT resurrect
   a compacted tombstone while preserving strictly-post-VV_c local ops.
5. Multi-step compensating forward-op `bim undo` / `bim redo` across CLI restarts and `bim sync`,
   proving doc.oplog and sync_ops prefix digests are strictly append-only.
"""

from __future__ import annotations

import base64
import datetime
import hashlib
import ipaddress
import json
import os
import socket
import sqlite3
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

MAGIC = b"BIMS"
PROTOCOL_VERSION = 3
TAG_HELLO = 1
TAG_DELTA = 2
TAG_PUSH = 3
TAG_ACK = 4
TAG_ERROR = 5
TAG_OPS_BROADCAST = 6
TAG_AUTH_ERROR = 10
TAG_CHECKPOINT_RESET = 11

MODE_ONE_SHOT = 0
MODE_LIVE = 1


def fail(msg: str) -> None:
    print(f"T27.1 FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run_bim(bim: str, args: list[str], *, ok=(0,), env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    merged_env = os.environ.copy()
    if env:
        merged_env.update(env)
    proc = subprocess.run([bim, *args], capture_output=True, text=True, timeout=30, env=merged_env)
    if proc.returncode not in ok:
        fail(f"bim {' '.join(args)} exited {proc.returncode} (expected {ok})\nstdout: {proc.stdout}\nstderr: {proc.stderr}")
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


def bim_show(bim: str, proj: Path, eid: str) -> dict:
    return json.loads(run_bim(bim, ["show", str(proj), eid, "--json"]).stdout)


def make_ca(cn: str):
    key = ec.generate_private_key(ec.SECP256R1())
    now = datetime.datetime.now(datetime.timezone.utc)
    subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, cn)])
    cert = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(subject)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=2))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
        .sign(key, hashes.SHA256())
    )
    return key, cert


def generate_certs(out_dir: Path) -> tuple[Path, Path, Path, Path]:
    ca_key, ca_cert = make_ca("OpenBIM Test CA")
    other_key, other_cert = make_ca("Untrusted CA")

    srv_key = ec.generate_private_key(ec.SECP256R1())
    now = datetime.datetime.now(datetime.timezone.utc)
    srv_subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")])
    srv_cert = (
        x509.CertificateBuilder()
        .subject_name(srv_subject)
        .issuer_name(ca_cert.subject)
        .public_key(srv_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=2))
        .add_extension(
            x509.SubjectAlternativeName([
                x509.IPAddress(ipaddress.IPv4Address("127.0.0.1")),
                x509.DNSName("localhost"),
            ]),
            critical=False,
        )
        .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
        .sign(ca_key, hashes.SHA256())
    )

    ca_pem = out_dir / "ca.pem"
    other_ca_pem = out_dir / "other_ca.pem"
    srv_pem = out_dir / "server.pem"
    srv_key_pem = out_dir / "server.key"

    ca_pem.write_bytes(ca_cert.public_bytes(serialization.Encoding.PEM))
    other_ca_pem.write_bytes(other_cert.public_bytes(serialization.Encoding.PEM))
    srv_pem.write_bytes(srv_cert.public_bytes(serialization.Encoding.PEM))
    srv_key_pem.write_bytes(
        srv_key.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.PKCS8,
            serialization.NoEncryption(),
        )
    )
    return ca_pem, other_ca_pem, srv_pem, srv_key_pem


class ServerProc:
    def __init__(self, bim: str, proj: Path, extra_args: list[str]):
        self.proc = subprocess.Popen(
            [bim, "sync", "serve", str(proj), "--port", "0", *extra_args],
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


# ---- Minimal RFC 6455 TLS WebSocket client for BIMS v3 frame assertions ----

def put_str(s: str) -> bytes:
    b = s.encode("utf-8")
    return struct.pack("<I", len(b)) + b


def put_opt_str(s: str | None) -> bytes:
    return b"\x00" if s is None else b"\x01" + put_str(s)


def encode_hello(peer: int, token: str | None, branch: str, mode: int, vv: list[tuple[int, int, int]] | None = None, horizon: list[tuple[int, int]] | None = None) -> bytes:
    vv = vv or []
    horizon = horizon or []
    out = bytearray(MAGIC)
    out += struct.pack("<IBI", PROTOCOL_VERSION, TAG_HELLO, peer)
    out += put_opt_str(token)
    out += put_str(branch)
    out += struct.pack("<BI", mode, len(vv))
    for p, c, d in vv:
        out += struct.pack("<IQQ", p, c, d)
    out += struct.pack("<I", len(horizon))
    for p, c in horizon:
        out += struct.pack("<IQ", p, c)
    return bytes(out)


def encode_create(counter: int, peer: int, name: str, kind: str) -> bytes:
    return struct.pack("<QIB", counter, peer, 0) + put_str(name) + put_str(kind)


def encode_push(stamped_ops: list[bytes]) -> bytes:
    out = bytearray(MAGIC)
    out += struct.pack("<IBI", PROTOCOL_VERSION, TAG_PUSH, len(stamped_ops))
    for op in stamped_ops:
        out += op
    return bytes(out)


class RawTlsWs:
    def __init__(self, port: int, ca_pem: Path):
        ctx = ssl.create_default_context(cafile=str(ca_pem))
        raw = socket.create_connection(("127.0.0.1", port), timeout=5)
        self.sock = ctx.wrap_socket(raw, server_hostname="127.0.0.1")
        self.sock.settimeout(5)
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        req = (
            f"GET / HTTP/1.1\r\n"
            f"Host: 127.0.0.1:{port}\r\n"
            f"Upgrade: websocket\r\n"
            f"Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            f"Sec-WebSocket-Version: 13\r\n\r\n"
        ).encode("ascii")
        self.sock.sendall(req)
        resp = b""
        while b"\r\n\r\n" not in resp:
            chunk = self.sock.recv(4096)
            if not chunk:
                fail("TLS WS handshake closed early")
            resp += chunk
        if b"101 " not in resp.split(b"\r\n", 1)[0]:
            fail(f"TLS WS handshake failed: {resp!r}")
        self.buf = resp.split(b"\r\n\r\n", 1)[1]

    def _read_exact(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise EOFError()
            self.buf += chunk
        data, self.buf = self.buf[:n], self.buf[n:]
        return data

    def send_binary(self, payload: bytes) -> None:
        mask = os.urandom(4)
        header = bytearray([0x82])
        n = len(payload)
        if n < 126:
            header.append(0x80 | n)
        elif n < 65536:
            header.append(0x80 | 126)
            header += struct.pack("!H", n)
        else:
            header.append(0x80 | 127)
            header += struct.pack("!Q", n)
        header += mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def recv_frame(self) -> tuple[int, bytes] | None:
        try:
            b0, b1 = self._read_exact(2)
        except (EOFError, ssl.SSLEOFError, ConnectionResetError):
            return None
        opcode = b0 & 0x0F
        masked = (b1 & 0x80) != 0
        length = b1 & 0x7F
        if length == 126:
            length = struct.unpack("!H", self._read_exact(2))[0]
        elif length == 127:
            length = struct.unpack("!Q", self._read_exact(8))[0]
        mask = self._read_exact(4) if masked else b""
        data = self._read_exact(length)
        if masked:
            data = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        return opcode, data

    def recv_bims(self) -> tuple[int, bytes] | None:
        while True:
            frame = self.recv_frame()
            if frame is None:
                return None
            opcode, data = frame
            if opcode == 0x8:  # Close
                return None
            if opcode == 0x9:  # Ping
                continue
            if opcode == 0xA:  # Pong
                continue
            if opcode != 0x2:
                fail(f"expected binary frame, got opcode {opcode}")
            if data[:4] != MAGIC:
                fail(f"bad BIMS magic: {data[:4]!r}")
            ver = struct.unpack("<I", data[4:8])[0]
            if ver != PROTOCOL_VERSION:
                fail(f"unexpected protocol version {ver}")
            return data[8], data[9:]

    def close(self) -> None:
        try:
            self.sock.close()
        except Exception:
            pass


def parse_auth_error(body: bytes) -> tuple[int, str]:
    code, n = struct.unpack("<HI", body[:6])
    return code, body[6 : 6 + n].decode("utf-8")


def sync_ops_rows(proj: Path) -> list[tuple[int, int, bytes]]:
    con = sqlite3.connect(proj / "bim.sqlite")
    try:
        return con.execute("SELECT peer, counter, op FROM sync_ops ORDER BY peer, counter").fetchall()
    finally:
        con.close()


def prefix_digest(rows: list[tuple[int, int, bytes]]) -> str:
    h = hashlib.sha256()
    for peer, counter, op in rows:
        h.update(struct.pack("<IQI", peer, counter, len(op)))
        h.update(op)
    return h.hexdigest()


def test_tls_auth_and_rbac(bim: str, tmp: Path, ca_pem: Path, other_ca_pem: Path, srv_pem: Path, srv_key: Path) -> None:
    print("  - TLS (wss://), single in-protocol Hello auth & discipline RBAC")
    srv = tmp / "srv_auth"
    p_arch = tmp / "p_arch"
    p_bad = tmp / "p_bad"
    for d in (srv, p_arch, p_bad):
        run_bim(bim, ["init", str(d)])

    apply_ops(
        bim,
        srv,
        [
            {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0.0}},
            {"op": "create", "id": "M1", "kind": "Material", "props": {"name": "Concrete"}},
            {"op": "create", "id": "WT1", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M1"}], "layer_role": ["core"]}},
        ],
        tmp,
        "seed.json",
    )
    initial_hash = bim_hash(bim, srv)

    auth_cfg = tmp / "auth.json"
    auth_cfg.write_text(
        json.dumps({
            "tokens": {
                "tok-arch": {"user": "alice", "disciplines": ["arch", "site", "annotation"], "role": "write", "branches": ["main"]},
                "tok-read": {"user": "bob", "role": "read"},
            }
        }),
        encoding="utf-8",
    )

    with ServerProc(bim, srv, ["--tls-cert", str(srv_pem), "--tls-key", str(srv_key), "--auth-config", str(auth_cfg)]) as s:
        url = f"wss://127.0.0.1:{s.port}"

        # Untrusted CA must fail TLS handshake.
        proc = run_bim(bim, ["sync", str(p_arch), url, "--token", "tok-arch"], ok=(2,), env={"BIMS_TLS_CA": str(other_ca_pem)})
        if "TLS" not in proc.stderr and "certificate" not in proc.stderr.lower():
            fail(f"expected TLS CA failure, got: {proc.stderr}")

        # Raw frame checks over TLS: 401 on missing/bad token, 403 on unauthorized branch, zero Delta leak.
        for label, tok, branch, want_code in [
            ("missing token", None, "main", 401),
            ("invalid token", "nope", "main", 401),
            ("unauthorized branch", "tok-arch", "secret", 403),
        ]:
            ws = RawTlsWs(s.port, ca_pem)
            try:
                ws.send_binary(encode_hello(900, tok, branch, MODE_ONE_SHOT))
                msg = ws.recv_bims()
                if msg is None or msg[0] != TAG_AUTH_ERROR:
                    fail(f"{label}: expected AuthError, got {msg}")
                code, _ = parse_auth_error(msg[1])
                if code != want_code:
                    fail(f"{label}: expected code {want_code}, got {code}")
                nxt = ws.recv_bims()
                if nxt is not None:
                    fail(f"{label}: expected immediate close after AuthError, got tag {nxt[0]}")
            finally:
                ws.close()

        # Live watcher authenticated as alice to confirm zero OpsBroadcast leaks on rejected writes.
        watcher = RawTlsWs(s.port, ca_pem)
        leaked: list[int] = []
        watcher_ready = threading.Event()
        stop_watch = threading.Event()
        try:
            watcher.send_binary(encode_hello(910, "tok-arch", "main", MODE_LIVE))
            m = watcher.recv_bims()
            if not m or m[0] != TAG_DELTA:
                fail(f"watcher expected Delta, got {m}")
            watcher.send_binary(encode_push([]))
            m = watcher.recv_bims()
            if not m or m[0] != TAG_ACK:
                fail(f"watcher expected Ack, got {m}")
            # Drain CatalogManifest + PresenceUpdate
            watcher.recv_bims()
            watcher.recv_bims()
            watcher.sock.settimeout(0.2)

            def watch_loop():
                watcher_ready.set()
                while not stop_watch.is_set():
                    try:
                        item = watcher.recv_bims()
                        if item and item[0] == TAG_OPS_BROADCAST:
                            leaked.append(item[0])
                    except socket.timeout:
                        continue
                    except Exception:
                        break

            t = threading.Thread(target=watch_loop, daemon=True)
            t.start()
            watcher_ready.wait(timeout=2)

            # Read-only user push -> 403, zero mutation, zero broadcast.
            ro = RawTlsWs(s.port, ca_pem)
            try:
                ro.send_binary(encode_hello(920, "tok-read", "main", MODE_ONE_SHOT))
                assert ro.recv_bims()[0] == TAG_DELTA
                ro.send_binary(encode_push([encode_create(1, 920, "W_ro", "Wall")]))
                resp = ro.recv_bims()
                if not resp or resp[0] != TAG_AUTH_ERROR or parse_auth_error(resp[1])[0] != 403:
                    fail(f"read-only push expected AuthError 403, got {resp}")
            finally:
                ro.close()

            # Out-of-discipline write (arch user creating struct Column in mixed batch) -> 403 atomically.
            apply_ops(
                bim,
                p_bad,
                [
                    {"op": "create", "id": "W_mixed", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 0, "x2": 3, "y2": 0, "height": 3}},
                    {"op": "create", "id": "C_bad", "kind": "Column", "props": {"x": 1, "y": 1, "base": {"ref": "L1"}, "top": {"ref": "L1"}, "section_b": 0.3, "section_h": 0.3, "material": {"ref": "M1"}}},
                ],
                tmp,
                "mixed.json",
            )
            proc = run_bim(bim, ["sync", str(p_bad), url, "--token", "tok-arch", "--tls-ca", str(ca_pem)], ok=(2,))
            if "403" not in proc.stderr:
                fail(f"expected 403 on out-of-discipline write, got: {proc.stderr}")

            time.sleep(0.35)
            stop_watch.set()
            t.join(timeout=2)
        finally:
            stop_watch.set()
            watcher.close()

        if leaked:
            fail(f"rejected writes leaked OpsBroadcast frames: {leaked}")
        if bim_hash(bim, srv) != initial_hash:
            fail("rejected writes mutated server state!")

        # CLI missing token -> 401.
        proc = run_bim(bim, ["sync", str(p_arch), url], ok=(2,), env={"BIMS_TLS_CA": str(ca_pem)})
        if "401" not in proc.stderr:
            fail(f"expected 401 on missing CLI token, got: {proc.stderr}")

        # Authorized arch write succeeds over wss:// using BIMS_TLS_CA.
        apply_ops(bim, p_arch, [{"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 0, "x2": 4, "y2": 0, "height": 3}}], tmp, "arch_ok.json")
        run_bim(bim, ["sync", str(p_arch), url, "--token", "tok-arch"], env={"BIMS_TLS_CA": str(ca_pem)})
        if bim_hash(bim, p_arch) != bim_hash(bim, srv):
            fail("authorized wss:// sync did not converge")
        if "W1" not in bim_entities(bim, srv):
            fail("authorized Wall W1 missing on server")


def test_compaction_and_checkpoint_reset(bim: str, tmp: Path, ca_pem: Path, srv_pem: Path, srv_key: Path) -> None:
    print("  - Compaction horizon VV_c, bim compact, and CheckpointReset tombstone safety")
    srv = tmp / "srv_cmp"
    a = tmp / "peer_a"
    b = tmp / "peer_b"
    for d in (srv, a, b):
        run_bim(bim, ["init", str(d)])

    with ServerProc(bim, srv, ["--tls-cert", str(srv_pem), "--tls-key", str(srv_key)]) as s:
        url = f"wss://127.0.0.1:{s.port}"
        env = {"BIMS_TLS_CA": str(ca_pem)}

        apply_ops(
            bim,
            a,
            [
                {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0.0}},
                {"op": "create", "id": "M1", "kind": "Material", "props": {"name": "Concrete"}},
                {"op": "create", "id": "WT1", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M1"}], "layer_role": ["core"]}},
                {"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0}},
                {"op": "create", "id": "W2", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 2, "x2": 5, "y2": 2, "height": 3.0}},
            ],
            tmp,
            "cmp_base.json",
        )
        run_bim(bim, ["sync", str(a), url], env=env)
        run_bim(bim, ["sync", str(b), url], env=env)
        assert "W2" in bim_entities(bim, b)

        # Peer A repeatedly overwrites W1.height and deletes W2, then syncs to server.
        updates = [{"op": "set", "id": "W1", "key": "height", "value": 3.0 + i * 0.1} for i in range(1, 31)]
        updates.append({"op": "delete", "id": "W2"})
        apply_ops(bim, a, updates, tmp, "cmp_updates.json")
        run_bim(bim, ["sync", str(a), url], env=env)

        pre_hash = bim_hash(bim, srv)
        pre_oplog_bytes = (srv / "doc.oplog").stat().st_size
        pre_sync_count = len(sync_ops_rows(srv))

        s.close()

    res = json.loads(run_bim(bim, ["compact", str(srv), "--json"]).stdout)
    post_hash = bim_hash(bim, srv)
    post_oplog_bytes = (srv / "doc.oplog").stat().st_size
    post_sync_count = len(sync_ops_rows(srv))

    if post_hash != pre_hash or res["content_hash"] != pre_hash:
        fail(f"compact changed content_hash: before={pre_hash}, after={post_hash}, json={res}")
    if post_oplog_bytes >= pre_oplog_bytes:
        fail(f"compact did not shrink doc.oplog: {pre_oplog_bytes} -> {post_oplog_bytes}")
    if post_sync_count >= pre_sync_count:
        fail(f"compact did not shrink sync_ops: {pre_sync_count} -> {post_sync_count}")
    if res["tombstones_removed"] < 1:
        fail(f"expected tombstones_removed >= 1, got {res}")
    if len(res["sha256"]) != 64 or len(res["public_key"]) != 64 or len(res["signature"]) != 128:
        fail(f"unexpected checkpoint signature fields: {res}")

    # Offline peer B creates W3 strictly post-VV_c while still holding pre-VV_c W2.
    apply_ops(
        bim,
        b,
        [{"op": "create", "id": "W3", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 4, "x2": 5, "y2": 4, "height": 3.0}}],
        tmp,
        "b_post.json",
    )

    with ServerProc(bim, srv, ["--tls-cert", str(srv_pem), "--tls-key", str(srv_key)]) as s:
        url = f"wss://127.0.0.1:{s.port}"
        env = {"BIMS_TLS_CA": str(ca_pem)}

        # Verify raw server emits CheckpointReset (NOT Delta) to pre-VV_c vector!
        ws = RawTlsWs(s.port, ca_pem)
        try:
            # Send empty vv (clearly does not dominate VV_c) and assert CheckpointReset.
            ws.send_binary(encode_hello(999, None, "main", MODE_ONE_SHOT, [], []))
            msg = ws.recv_bims()
            if msg is None or msg[0] != TAG_CHECKPOINT_RESET:
                fail(f"expected CheckpointReset for pre-VV_c peer, got {None if msg is None else msg[0]}")
        finally:
            ws.close()

        # Sync offline peer B: W2 must NOT resurrect; W3 MUST survive and replicate!
        run_bim(bim, ["sync", str(b), url], env=env)
        if bim_hash(bim, b) != bim_hash(bim, srv):
            fail("peer B and server did not converge after CheckpointReset")
        srv_ents = bim_entities(bim, srv)
        b_ents = bim_entities(bim, b)
        if "W2" in srv_ents or "W2" in b_ents:
            fail(f"compacted tombstone W2 was resurrected! srv={srv_ents}, b={b_ents}")
        if "W3" not in srv_ents or "W3" not in b_ents:
            fail(f"strictly-post-VV_c local edit W3 was lost! srv={srv_ents}, b={b_ents}")

        # Second sync is an idempotent no-op.
        b_log_before = (b / "doc.oplog").read_bytes()
        run_bim(bim, ["sync", str(b), url], env=env)
        if (b / "doc.oplog").read_bytes() != b_log_before:
            fail("second sync after CheckpointReset rewrote doc.oplog")


def test_compensating_undo_redo(bim: str, tmp: Path) -> None:
    print("  - Multi-step compensating forward-op bim undo / bim redo across restarts & sync")
    srv = tmp / "srv_undo"
    u1 = tmp / "u1"
    u2 = tmp / "u2"
    for d in (srv, u1, u2):
        run_bim(bim, ["init", str(d)])

    with ServerProc(bim, srv, []) as s:
        url = f"ws://127.0.0.1:{s.port}"

        # tx 1: create L1, M1, WT1, W1 (height 3.0)
        apply_ops(
            bim,
            u1,
            [
                {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0.0}},
                {"op": "create", "id": "M1", "kind": "Material", "props": {"name": "Concrete"}},
                {"op": "create", "id": "WT1", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M1"}], "layer_role": ["core"]}},
                {"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0}},
            ],
            tmp,
            "u_tx1.json",
        )
        h1 = bim_hash(bim, u1)
        run_bim(bim, ["sync", str(u1), url])
        run_bim(bim, ["sync", str(u2), url])

        # tx 2: modify W1.height=4.5, add fire_rating="REI60", create W2
        apply_ops(
            bim,
            u1,
            [
                {"op": "set", "id": "W1", "key": "height", "value": 4.5},
                {"op": "set", "id": "W1", "key": "fire_rating", "value": "REI60"},
                {"op": "create", "id": "W2", "kind": "Wall", "props": {"level": {"ref": "L1"}, "type": {"ref": "WT1"}, "x1": 0, "y1": 3, "x2": 5, "y2": 3, "height": 2.8}},
            ],
            tmp,
            "u_tx2.json",
        )
        h2 = bim_hash(bim, u1)
        run_bim(bim, ["sync", str(u1), url])

        # tx 3: delete W1, update W2.height=5.0
        apply_ops(
            bim,
            u1,
            [
                {"op": "delete", "id": "W1"},
                {"op": "set", "id": "W2", "key": "height", "value": 5.0},
            ],
            tmp,
            "u_tx3.json",
        )
        h3 = bim_hash(bim, u1)
        run_bim(bim, ["sync", str(u1), url])

        # Capture strictly-append-only prefixes BEFORE undo/redo.
        oplog_p0 = (u1 / "doc.oplog").read_bytes()
        sync_rows_0 = sync_ops_rows(u1)
        sync_digest_0 = prefix_digest(sync_rows_0)

        # Undo 1 step (revert tx 3 -> h2)
        run_bim(bim, ["undo", str(u1)])
        if bim_hash(bim, u1) != h2:
            fail(f"undo 1 expected {h2}, got {bim_hash(bim, u1)}")
        oplog_p1 = (u1 / "doc.oplog").read_bytes()
        if not oplog_p1.startswith(oplog_p0) or len(oplog_p1) <= len(oplog_p0):
            fail("undo 1 truncated or failed to append doc.oplog")

        # Undo 1 more step (revert tx 2 -> h1; fire_rating removed, W2 deleted, W1.height=3.0)
        run_bim(bim, ["undo", str(u1)])
        if bim_hash(bim, u1) != h1:
            fail(f"undo 2 expected {h1}, got {bim_hash(bim, u1)}")
        if "fire_rating" in bim_show(bim, u1, "W1")["props"]:
            fail("undo 2 did not remove added prop fire_rating")
        oplog_p2 = (u1 / "doc.oplog").read_bytes()
        if not oplog_p2.startswith(oplog_p1) or len(oplog_p2) <= len(oplog_p1):
            fail("undo 2 truncated or failed to append doc.oplog")

        # Redo 2 steps (re-apply tx 2 and tx 3 -> h3)
        run_bim(bim, ["redo", str(u1), "--steps", "2"])
        if bim_hash(bim, u1) != h3:
            fail(f"redo --steps 2 expected {h3}, got {bim_hash(bim, u1)}")
        oplog_p3 = (u1 / "doc.oplog").read_bytes()
        if not oplog_p3.startswith(oplog_p2) or len(oplog_p3) <= len(oplog_p2):
            fail("redo truncated or failed to append doc.oplog")

        # Undo 2 steps again -> h1, sync with u2, verify convergence and exact prefix digest!
        run_bim(bim, ["undo", str(u1), "--steps", "2"])
        if bim_hash(bim, u1) != h1:
            fail(f"undo --steps 2 expected {h1}, got {bim_hash(bim, u1)}")

        run_bim(bim, ["sync", str(u1), url])
        run_bim(bim, ["sync", str(u2), url])
        for label, d in (("u1", u1), ("srv", srv), ("u2", u2)):
            if bim_hash(bim, d) != h1:
                fail(f"{label} did not converge to undone hash {h1}: got {bim_hash(bim, d)}")

        sync_rows_after = sync_ops_rows(u1)
        if len(sync_rows_after) <= len(sync_rows_0):
            fail("sync_ops did not grow with compensating forward ops")
        # Every original (peer, counter, op) entry must remain verbatim in the prefix.
        kept_prefix = [r for r in sync_rows_after if (r[0], r[1]) in {(x[0], x[1]) for x in sync_rows_0}]
        if prefix_digest(kept_prefix) != sync_digest_0:
            fail("OpLog prefix digest was NOT preserved across undo/redo/sync!")

        con = sqlite3.connect(u1 / "bim.sqlite")
        try:
            kinds = {row[0] for row in con.execute("SELECT kind FROM tx_groups").fetchall()}
        finally:
            con.close()
        if not {"apply", "undo", "redo"}.issubset(kinds):
            fail(f"tx_groups missing expected kinds: {kinds}")

        # Over-undoing fails cleanly (exit 2) without changing anything.
        run_bim(bim, ["undo", str(u1), "--steps", "5"], ok=(2,))
        if bim_hash(bim, u1) != h1:
            fail("failed over-undo mutated state")


def main() -> None:
    if len(sys.argv) != 2:
        fail(f"usage: {sys.argv[0]} <bim-bin>")
    bim = sys.argv[1]
    with tempfile.TemporaryDirectory(prefix="bim-t27-1-") as raw:
        tmp = Path(raw)
        ca_pem, other_ca_pem, srv_pem, srv_key = generate_certs(tmp)
        test_tls_auth_and_rbac(bim, tmp, ca_pem, other_ca_pem, srv_pem, srv_key)
        test_compaction_and_checkpoint_reset(bim, tmp, ca_pem, srv_pem, srv_key)
        test_compensating_undo_redo(bim, tmp)
    print("T27.1 oracle checks passed")


if __name__ == "__main__":
    main()
