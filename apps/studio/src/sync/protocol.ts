// Exact TypeScript implementation of the `bim-sync` binary WebSocket wire protocol
// (`crates/bim-sync/src/proto.rs`, `codec.rs`, `log.rs`).

import { type DocOp, type Entity, type Value, isRefValue } from "../state/types";

export const MAGIC_0 = 0x42; // 'B'
export const MAGIC_1 = 0x49; // 'I'
export const MAGIC_2 = 0x4d; // 'M'
export const MAGIC_3 = 0x53; // 'S'
export const PROTOCOL_VERSION = 3;

const TAG_HELLO = 1;
const TAG_DELTA = 2;
const TAG_PUSH = 3;
const TAG_ACK = 4;
const TAG_ERROR = 5;
const TAG_OPS_BROADCAST = 6;
const TAG_PRESENCE_UPDATE = 7;
const TAG_CATALOG_MANIFEST = 8;
const TAG_CATALOG_BLOB = 9;
const TAG_AUTH_ERROR = 10;
const TAG_CHECKPOINT_RESET = 11;
const TAG_BRANCH_LIST = 12;
const TAG_BRANCH_REFS = 13;

const MODE_ONE_SHOT = 0;
const MODE_LIVE = 1;

const VAL_NUM = 0;
const VAL_TEXT = 1;
const VAL_REF = 2;
const VAL_BOOL = 3;
const VAL_LIST = 4;

const OP_CREATE = 0;
const OP_SET = 1;
const OP_DELETE = 2;

export const MAX_VALUE_DEPTH = 128;
const MAX_COUNTER = 9223372036854775807n; // i64::MAX

const FNV_OFFSET = 0xcbf29ce484222325n;
const FNV_PRIME = 0x00000100000001b3n;
const MASK64 = 0xffffffffffffffffn;
const FINAL_MUL = 0xff51afd7ed558ccdn;

export const PRESENCE_PREFIX = "__presence__:";

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder("utf-8", { fatal: true });

export type SessionMode = "one-shot" | "live";

export interface Stamp {
  readonly counter: bigint;
  readonly peer: number;
}

export type SyncValue =
  | { readonly t: "num"; readonly v: number }
  | { readonly t: "text"; readonly v: string }
  | { readonly t: "ref"; readonly v: string }
  | { readonly t: "bool"; readonly v: boolean }
  | { readonly t: "list"; readonly v: readonly SyncValue[] };

export type SyncOp =
  | { readonly op: "create"; readonly name: string; readonly kind: string }
  | { readonly op: "set"; readonly name: string; readonly key: string; readonly value: SyncValue }
  | { readonly op: "delete"; readonly name: string };

export interface StampedOp {
  readonly stamp: Stamp;
  readonly op: SyncOp;
}

export interface Summary {
  readonly vv: Map<number, bigint>;
  readonly digests: Map<number, bigint>;
}

export interface PresencePeer {
  readonly peer: number;
  readonly label: string;
  readonly colorIndex: number;
}

export interface CatalogEntry {
  readonly name: string;
  readonly hash: bigint;
  readonly size: bigint;
}

export interface CheckpointSnapshot {
  readonly vv: Map<number, bigint>;
  readonly contentHash: bigint;
  readonly ops: StampedOp[];
  readonly publicKey: Uint8Array;
  readonly sha256: Uint8Array;
  readonly signature: Uint8Array;
}

export interface BranchRefInfo {
  readonly name: string;
  readonly headRev: string;
  readonly opCount: bigint;
}

export type SyncMessage =
  | {
      readonly type: "hello";
      readonly peer: number;
      readonly token?: string | null;
      readonly branch: string;
      readonly mode: SessionMode;
      readonly summary: Summary;
      readonly horizon: Map<number, bigint>;
    }
  | { readonly type: "delta"; readonly summary: Summary; readonly ops: StampedOp[] }
  | { readonly type: "push"; readonly ops: StampedOp[] }
  | { readonly type: "ack"; readonly ops: StampedOp[] }
  | { readonly type: "error"; readonly message: string }
  | { readonly type: "opsBroadcast"; readonly ops: StampedOp[] }
  | { readonly type: "presenceUpdate"; readonly peers: PresencePeer[] }
  | { readonly type: "catalogManifest"; readonly entries: CatalogEntry[] }
  | { readonly type: "catalogBlob"; readonly name: string; readonly data: Uint8Array }
  | { readonly type: "authError"; readonly code: number; readonly message: string }
  | { readonly type: "checkpointReset"; readonly snapshot: CheckpointSnapshot; readonly ops: StampedOp[] }
  | { readonly type: "branchList" }
  | { readonly type: "branchRefs"; readonly branches: BranchRefInfo[] };

class ByteWriter {
  private buf = new Uint8Array(256);
  private view = new DataView(this.buf.buffer);
  private pos = 0;

  private ensure(extra: number): void {
    const needed = this.pos + extra;
    if (needed <= this.buf.length) return;
    let nextCap = this.buf.length * 2;
    while (nextCap < needed) nextCap *= 2;
    const next = new Uint8Array(nextCap);
    next.set(this.buf.subarray(0, this.pos));
    this.buf = next;
    this.view = new DataView(this.buf.buffer);
  }

  u8(x: number): void {
    this.ensure(1);
    this.buf[this.pos++] = x & 0xff;
  }

  u16(x: number): void {
    this.ensure(2);
    this.view.setUint16(this.pos, x & 0xffff, true);
    this.pos += 2;
  }

  u32(x: number): void {
    this.ensure(4);
    this.view.setUint32(this.pos, x >>> 0, true);
    this.pos += 4;
  }

  u64(x: bigint): void {
    this.ensure(8);
    this.view.setBigUint64(this.pos, x & MASK64, true);
    this.pos += 8;
  }

  f64(x: number): void {
    this.ensure(8);
    this.view.setFloat64(this.pos, x, true);
    this.pos += 8;
  }

  str(s: string): void {
    const bytes = textEncoder.encode(s);
    this.u32(bytes.length);
    this.ensure(bytes.length);
    this.buf.set(bytes, this.pos);
    this.pos += bytes.length;
  }

  optStr(s: string | null | undefined): void {
    if (s === null || s === undefined) {
      this.u8(0);
    } else {
      this.u8(1);
      this.str(s);
    }
  }

  vv(vec: ReadonlyMap<number, bigint>): void {
    const peers = Array.from(vec.keys()).sort((a, b) => a - b);
    this.u32(peers.length);
    for (const peer of peers) {
      this.u32(peer);
      this.u64(vec.get(peer)!);
    }
  }

  bytes(b: Uint8Array): void {
    this.ensure(b.length);
    this.buf.set(b, this.pos);
    this.pos += b.length;
  }

  finish(): Uint8Array {
    return this.buf.slice(0, this.pos);
  }
}

class ByteReader {
  private readonly view: DataView;
  private pos = 0;

  constructor(private readonly buf: Uint8Array) {
    this.view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  }

  get remaining(): number {
    return this.buf.length - this.pos;
  }

  private take(n: number): Uint8Array {
    if (n < 0 || n > this.remaining) {
      throw new Error(`truncated frame: need ${n} bytes, ${this.remaining} left`);
    }
    const slice = this.buf.subarray(this.pos, this.pos + n);
    this.pos += n;
    return slice;
  }

  u8(): number {
    return this.take(1)[0]!;
  }

  u16(): number {
    if (this.remaining < 2) throw new Error("truncated u16");
    const v = this.view.getUint16(this.pos, true);
    this.pos += 2;
    return v;
  }

  u32(): number {
    if (this.remaining < 4) throw new Error("truncated u32");
    const v = this.view.getUint32(this.pos, true);
    this.pos += 4;
    return v;
  }

  u64(): bigint {
    if (this.remaining < 8) throw new Error("truncated u64");
    const v = this.view.getBigUint64(this.pos, true);
    this.pos += 8;
    return v;
  }

  f64(): number {
    if (this.remaining < 8) throw new Error("truncated f64");
    const v = this.view.getFloat64(this.pos, true);
    this.pos += 8;
    return v;
  }

  str(): string {
    const len = this.u32();
    const raw = this.take(len);
    return textDecoder.decode(raw);
  }

  optStr(): string | null {
    const tag = this.u8();
    if (tag === 0) return null;
    if (tag === 1) return this.str();
    throw new Error(`an optional string tag is ${tag}, not 0 or 1`);
  }

  fixed(n: number): Uint8Array {
    return this.take(n).slice();
  }

  vv(): Map<number, bigint> {
    const n = this.count(12);
    const out = new Map<number, bigint>();
    let lastPeer: number | null = null;
    for (let i = 0; i < n; i++) {
      const peer = this.u32();
      if (lastPeer !== null && lastPeer >= peer) {
        throw new Error("version vector peers not strictly ascending");
      }
      lastPeer = peer;
      const counter = this.u64();
      if (counter === 0n || counter > MAX_COUNTER) {
        throw new Error(`version vector counter out of range: ${counter}`);
      }
      out.set(peer, counter);
    }
    return out;
  }

  bytes(): Uint8Array {
    const len = this.u32();
    return this.take(len).slice();
  }

  count(minBytes: number): number {
    const n = this.u32();
    if (n > Math.floor(this.remaining / minBytes)) {
      throw new Error(`count ${n} cannot fit in ${this.remaining} remaining bytes`);
    }
    return n;
  }

  value(depth = 0): SyncValue {
    const tag = this.u8();
    switch (tag) {
      case VAL_NUM: {
        const v = this.f64();
        if (!Number.isFinite(v)) throw new Error("non-finite number in sync frame");
        return { t: "num", v };
      }
      case VAL_TEXT:
        return { t: "text", v: this.str() };
      case VAL_REF:
        return { t: "ref", v: this.str() };
      case VAL_BOOL: {
        const b = this.u8();
        if (b !== 0 && b !== 1) throw new Error(`invalid bool byte ${b}`);
        return { t: "bool", v: b === 1 };
      }
      case VAL_LIST: {
        if (depth >= MAX_VALUE_DEPTH) throw new Error("sync value list nested too deep");
        const n = this.count(2);
        const items: SyncValue[] = new Array(n);
        for (let i = 0; i < n; i++) {
          items[i] = this.value(depth + 1);
        }
        return { t: "list", v: items };
      }
      default:
        throw new Error(`unknown sync value tag ${tag}`);
    }
  }

  op(): SyncOp {
    const tag = this.u8();
    switch (tag) {
      case OP_CREATE: {
        const name = this.str();
        const kind = this.str();
        if (!kind) throw new Error("create op missing kind");
        return { op: "create", name, kind };
      }
      case OP_SET: {
        const name = this.str();
        const key = this.str();
        const value = this.value(0);
        return { op: "set", name, key, value };
      }
      case OP_DELETE:
        return { op: "delete", name: this.str() };
      default:
        throw new Error(`unknown sync op tag ${tag}`);
    }
  }

  stamped(): StampedOp {
    const counter = this.u64();
    const peer = this.u32();
    if (counter === 0n || counter > MAX_COUNTER) {
      throw new Error(`counter out of range: ${counter}`);
    }
    return { stamp: { counter, peer }, op: this.op() };
  }

  summary(): Summary {
    const n = this.count(20);
    const vv = new Map<number, bigint>();
    const digests = new Map<number, bigint>();
    let lastPeer: number | null = null;
    for (let i = 0; i < n; i++) {
      const peer = this.u32();
      if (lastPeer !== null && lastPeer >= peer) {
        throw new Error("version vector peers not strictly ascending");
      }
      lastPeer = peer;
      const counter = this.u64();
      if (counter === 0n || counter > MAX_COUNTER) {
        throw new Error(`summary counter out of range: ${counter}`);
      }
      const digest = this.u64();
      vv.set(peer, counter);
      digests.set(peer, digest);
    }
    return { vv, digests };
  }

  ops(): StampedOp[] {
    const n = this.count(17);
    const out: StampedOp[] = new Array(n);
    for (let i = 0; i < n; i++) {
      out[i] = this.stamped();
    }
    return out;
  }

  finish(): void {
    if (this.remaining !== 0) {
      throw new Error(`${this.remaining} unexpected trailing bytes`);
    }
  }
}

function writeValue(w: ByteWriter, v: SyncValue): void {
  switch (v.t) {
    case "num":
      w.u8(VAL_NUM);
      w.f64(v.v);
      break;
    case "text":
      w.u8(VAL_TEXT);
      w.str(v.v);
      break;
    case "ref":
      w.u8(VAL_REF);
      w.str(v.v);
      break;
    case "bool":
      w.u8(VAL_BOOL);
      w.u8(v.v ? 1 : 0);
      break;
    case "list":
      w.u8(VAL_LIST);
      w.u32(v.v.length);
      for (let i = 0; i < v.v.length; i++) {
        writeValue(w, v.v[i]!);
      }
      break;
  }
}

export function encodeOp(op: SyncOp): Uint8Array {
  const w = new ByteWriter();
  writeOp(w, op);
  return w.finish();
}

function writeOp(w: ByteWriter, op: SyncOp): void {
  switch (op.op) {
    case "create":
      w.u8(OP_CREATE);
      w.str(op.name);
      w.str(op.kind);
      break;
    case "set":
      w.u8(OP_SET);
      w.str(op.name);
      w.str(op.key);
      writeValue(w, op.value);
      break;
    case "delete":
      w.u8(OP_DELETE);
      w.str(op.name);
      break;
  }
}

function writeSummary(w: ByteWriter, summary: Summary): void {
  const peers = Array.from(summary.vv.keys()).sort((a, b) => a - b);
  w.u32(peers.length);
  for (const peer of peers) {
    const counter = summary.vv.get(peer)!;
    const digest = summary.digests.get(peer) ?? 0n;
    w.u32(peer);
    w.u64(counter);
    w.u64(digest);
  }
}

function writeOps(w: ByteWriter, ops: readonly StampedOp[]): void {
  w.u32(ops.length);
  for (let i = 0; i < ops.length; i++) {
    const item = ops[i]!;
    w.u64(item.stamp.counter);
    w.u32(item.stamp.peer);
    writeOp(w, item.op);
  }
}

export function encodeMessage(msg: SyncMessage): Uint8Array {
  const w = new ByteWriter();
  w.u8(MAGIC_0);
  w.u8(MAGIC_1);
  w.u8(MAGIC_2);
  w.u8(MAGIC_3);
  w.u32(PROTOCOL_VERSION);
  switch (msg.type) {
    case "hello":
      w.u8(TAG_HELLO);
      w.u32(msg.peer);
      w.optStr(msg.token);
      w.str(msg.branch);
      w.u8(msg.mode === "live" ? MODE_LIVE : MODE_ONE_SHOT);
      writeSummary(w, msg.summary);
      w.vv(msg.horizon);
      break;
    case "delta":
      w.u8(TAG_DELTA);
      writeSummary(w, msg.summary);
      writeOps(w, msg.ops);
      break;
    case "push":
      w.u8(TAG_PUSH);
      writeOps(w, msg.ops);
      break;
    case "ack":
      w.u8(TAG_ACK);
      writeOps(w, msg.ops);
      break;
    case "error":
      w.u8(TAG_ERROR);
      w.str(msg.message);
      break;
    case "opsBroadcast":
      w.u8(TAG_OPS_BROADCAST);
      writeOps(w, msg.ops);
      break;
    case "presenceUpdate":
      w.u8(TAG_PRESENCE_UPDATE);
      w.u32(msg.peers.length);
      for (const p of msg.peers) {
        w.u32(p.peer);
        w.str(p.label);
        w.u8(p.colorIndex & 0xff);
      }
      break;
    case "catalogManifest":
      w.u8(TAG_CATALOG_MANIFEST);
      w.u32(msg.entries.length);
      for (const e of msg.entries) {
        w.str(e.name);
        w.u64(e.hash);
        w.u64(e.size);
      }
      break;
    case "catalogBlob":
      w.u8(TAG_CATALOG_BLOB);
      w.str(msg.name);
      w.u32(msg.data.length);
      w.bytes(msg.data);
      break;
    case "authError":
      w.u8(TAG_AUTH_ERROR);
      w.u16(msg.code);
      w.str(msg.message);
      break;
    case "checkpointReset":
      w.u8(TAG_CHECKPOINT_RESET);
      w.vv(msg.snapshot.vv);
      w.u64(msg.snapshot.contentHash);
      writeOps(w, msg.snapshot.ops);
      w.bytes(msg.snapshot.publicKey);
      w.bytes(msg.snapshot.sha256);
      w.bytes(msg.snapshot.signature);
      writeOps(w, msg.ops);
      break;
    case "branchList":
      w.u8(TAG_BRANCH_LIST);
      break;
    case "branchRefs":
      w.u8(TAG_BRANCH_REFS);
      w.u32(msg.branches.length);
      for (const b of msg.branches) {
        w.str(b.name);
        w.str(b.headRev);
        w.u64(b.opCount);
      }
      break;
  }
  return w.finish();
}

export function decodeMessage(frame: Uint8Array): SyncMessage {
  const r = new ByteReader(frame);
  if (r.remaining < 9) throw new Error("sync frame too short");
  if (r.u8() !== MAGIC_0 || r.u8() !== MAGIC_1 || r.u8() !== MAGIC_2 || r.u8() !== MAGIC_3) {
    throw new Error("bad sync magic");
  }
  const version = r.u32();
  if (version !== PROTOCOL_VERSION) {
    throw new Error(`unsupported sync protocol version ${version}`);
  }
  const tag = r.u8();
  let msg: SyncMessage;
  switch (tag) {
    case TAG_HELLO: {
      const peer = r.u32();
      const token = r.optStr();
      const branch = r.str();
      const modeByte = r.u8();
      if (modeByte !== MODE_ONE_SHOT && modeByte !== MODE_LIVE) {
        throw new Error(`unknown session mode ${modeByte}`);
      }
      const summary = r.summary();
      const horizon = r.vv();
      msg = {
        type: "hello",
        peer,
        token,
        branch,
        mode: modeByte === MODE_LIVE ? "live" : "one-shot",
        summary,
        horizon,
      };
      break;
    }
    case TAG_DELTA:
      msg = { type: "delta", summary: r.summary(), ops: r.ops() };
      break;
    case TAG_PUSH:
      msg = { type: "push", ops: r.ops() };
      break;
    case TAG_ACK:
      msg = { type: "ack", ops: r.ops() };
      break;
    case TAG_ERROR:
      msg = { type: "error", message: r.str() };
      break;
    case TAG_OPS_BROADCAST:
      msg = { type: "opsBroadcast", ops: r.ops() };
      break;
    case TAG_PRESENCE_UPDATE: {
      const n = r.count(9);
      const peers: PresencePeer[] = new Array(n);
      for (let i = 0; i < n; i++) {
        const peer = r.u32();
        const label = r.str();
        const colorIndex = r.u8();
        peers[i] = { peer, label, colorIndex };
      }
      msg = { type: "presenceUpdate", peers };
      break;
    }
    case TAG_CATALOG_MANIFEST: {
      const n = r.count(20);
      const entries: CatalogEntry[] = new Array(n);
      for (let i = 0; i < n; i++) {
        const name = r.str();
        const hash = r.u64();
        const size = r.u64();
        entries[i] = { name, hash, size };
      }
      msg = { type: "catalogManifest", entries };
      break;
    }
    case TAG_CATALOG_BLOB:
      msg = { type: "catalogBlob", name: r.str(), data: r.bytes() };
      break;
    case TAG_AUTH_ERROR:
      msg = { type: "authError", code: r.u16(), message: r.str() };
      break;
    case TAG_CHECKPOINT_RESET: {
      const vv = r.vv();
      const contentHash = r.u64();
      const ckptOps = r.ops();
      const publicKey = r.fixed(32);
      const sha256 = r.fixed(32);
      const signature = r.fixed(64);
      const ops = r.ops();
      msg = {
        type: "checkpointReset",
        snapshot: { vv, contentHash, ops: ckptOps, publicKey, sha256, signature },
        ops,
      };
      break;
    }
    case TAG_BRANCH_LIST:
      msg = { type: "branchList" };
      break;
    case TAG_BRANCH_REFS: {
      const n = r.count(16);
      const branches: BranchRefInfo[] = new Array(n);
      for (let i = 0; i < n; i++) {
        const name = r.str();
        const headRev = r.str();
        const opCount = r.u64();
        branches[i] = { name, headRev, opCount };
      }
      msg = { type: "branchRefs", branches };
      break;
    }
    default:
      throw new Error(`unknown sync message tag ${tag}`);
  }
  r.finish();
  return msg;
}

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function stampCmp(a: Stamp, b: Stamp): number {
  if (a.counter < b.counter) return -1;
  if (a.counter > b.counter) return 1;
  return a.peer - b.peer;
}

function foldBytes(h: bigint, bytes: Uint8Array): bigint {
  let out = h;
  for (let i = 0; i < bytes.length; i++) {
    out ^= BigInt(bytes[i]!);
    out = (out * FNV_PRIME) & MASK64;
  }
  return out;
}

function foldU64(h: bigint, x: bigint): bigint {
  let out = h;
  let v = x & MASK64;
  for (let i = 0; i < 8; i++) {
    out ^= v & 0xffn;
    out = (out * FNV_PRIME) & MASK64;
    v >>= 8n;
  }
  return out;
}

interface StoredPeerEntry {
  readonly counter: bigint;
  readonly op: SyncOp;
  readonly opBytes: Uint8Array;
}

interface PeerBucket {
  entries: StoredPeerEntry[];
  index: Map<bigint, StoredPeerEntry>;
  maxCounter: bigint;
  digestCache: bigint | null;
}

export class SyncOpLog {
  private readonly peers = new Map<number, PeerBucket>();
  private clockVal = 0n;
  private horizonVal = new Map<number, bigint>();

  get clock(): bigint {
    return this.clockVal;
  }

  get horizon(): Map<number, bigint> {
    return new Map(this.horizonVal);
  }

  clear(): void {
    this.peers.clear();
    this.clockVal = 0n;
    this.horizonVal.clear();
  }

  resetFromCheckpoint(snapshot: CheckpointSnapshot, postOps: readonly StampedOp[]): StampedOp[] {
    const localPost: StampedOp[] = [];
    for (const [peer, bucket] of this.peers) {
      const h = snapshot.vv.get(peer) ?? 0n;
      for (const e of bucket.entries) {
        if (e.counter > h) {
          localPost.push({ stamp: { counter: e.counter, peer }, op: e.op });
        }
      }
    }
    this.peers.clear();
    this.clockVal = 0n;
    this.horizonVal = new Map(snapshot.vv);
    this.insertAll(snapshot.ops);
    this.insertAll(postOps);
    this.insertAll(localPost);
    // Advance clock past horizon counters so subsequent local ops are strictly above VV_c.
    for (const counter of snapshot.vv.values()) {
      if (counter > this.clockVal) this.clockVal = counter;
    }
    return localPost;
  }

  get vv(): Map<number, bigint> {
    const out = new Map<number, bigint>();
    for (const [peer, bucket] of this.peers) {
      if (bucket.maxCounter > 0n) out.set(peer, bucket.maxCounter);
    }
    return out;
  }

  summary(): Summary {
    const vv = new Map<number, bigint>();
    const digests = new Map<number, bigint>();
    for (const [peer, bucket] of this.peers) {
      if (bucket.maxCounter <= 0n) continue;
      vv.set(peer, bucket.maxCounter);
      if (bucket.digestCache === null) {
        bucket.digestCache = this.computeBucketDigest(bucket);
      }
      digests.set(peer, bucket.digestCache);
    }
    return { vv, digests };
  }

  private computeBucketDigest(bucket: PeerBucket): bigint {
    let h = FNV_OFFSET;
    for (let i = 0; i < bucket.entries.length; i++) {
      const e = bucket.entries[i]!;
      const len = BigInt(8 + e.opBytes.length);
      h = foldU64(h, len);
      h = foldU64(h, e.counter);
      h = foldBytes(h, e.opBytes);
    }
    h ^= h >> 33n;
    h = (h * FINAL_MUL) & MASK64;
    h ^= h >> 33n;
    return h;
  }

  insertAll(ops: readonly StampedOp[]): number {
    let added = 0;
    const touched = new Set<PeerBucket>();
    for (let i = 0; i < ops.length; i++) {
      const item = ops[i]!;
      const peer = item.stamp.peer;
      const counter = item.stamp.counter;
      const encoded = encodeOp(item.op);
      let bucket = this.peers.get(peer);
      if (!bucket) {
        bucket = { entries: [], index: new Map(), maxCounter: 0n, digestCache: 0n };
        this.peers.set(peer, bucket);
      }
      const existing = bucket.index.get(counter);
      if (existing) {
        if (!bytesEqual(existing.opBytes, encoded)) {
          throw new Error(`sync conflict at peer ${peer} counter ${counter}`);
        }
        continue;
      }
      const entry: StoredPeerEntry = { counter, op: item.op, opBytes: encoded };
      bucket.index.set(counter, entry);
      bucket.entries.push(entry);
      if (counter > bucket.maxCounter) bucket.maxCounter = counter;
      if (counter > this.clockVal) this.clockVal = counter;
      touched.add(bucket);
      added++;
    }
    for (const bucket of touched) {
      // Keep entries strictly sorted by counter for canonical digest computation.
      let sorted = true;
      for (let i = 1; i < bucket.entries.length; i++) {
        if (bucket.entries[i]!.counter < bucket.entries[i - 1]!.counter) {
          sorted = false;
          break;
        }
      }
      if (!sorted) {
        bucket.entries.sort((a, b) => (a.counter < b.counter ? -1 : a.counter > b.counter ? 1 : 0));
      }
      bucket.digestCache = null;
    }
    return added;
  }

  missingFor(vv: ReadonlyMap<number, bigint>): StampedOp[] {
    const out: StampedOp[] = [];
    const peerIds = Array.from(this.peers.keys()).sort((a, b) => a - b);
    for (const peer of peerIds) {
      const bucket = this.peers.get(peer)!;
      const held = vv.get(peer) ?? 0n;
      if (bucket.maxCounter <= held) continue;
      for (let i = 0; i < bucket.entries.length; i++) {
        const e = bucket.entries[i]!;
        if (e.counter > held) {
          out.push({ stamp: { counter: e.counter, peer }, op: e.op });
        }
      }
    }
    return out;
  }

  stampLocal(peer: number, ops: readonly SyncOp[]): StampedOp[] {
    let counter = this.clockVal;
    const out: StampedOp[] = new Array(ops.length);
    for (let i = 0; i < ops.length; i++) {
      counter += 1n;
      out[i] = { stamp: { counter, peer }, op: ops[i]! };
    }
    return out;
  }

  materialize(): { entities: Map<string, Entity>; presence: PresencePeer[] } {
    interface EntState {
      created: { stamp: Stamp; kind: string } | null;
      deleted: Stamp | null;
      props: Map<string, { stamp: Stamp; value: Value }>;
    }
    const states = new Map<string, EntState>();
    const presenceMap = new Map<number, PresencePeer>();

    for (const [peer, bucket] of this.peers) {
      for (let i = 0; i < bucket.entries.length; i++) {
        const entry = bucket.entries[i]!;
        const stamp: Stamp = { counter: entry.counter, peer };
        const op = entry.op;

        if (op.op === "delete" && op.name.startsWith(PRESENCE_PREFIX)) {
          const parsed = parsePresenceName(op.name);
          if (parsed) presenceMap.set(parsed.peer, parsed);
          continue;
        }

        let st = states.get(op.name);
        if (!st) {
          st = { created: null, deleted: null, props: new Map() };
          states.set(op.name, st);
        }
        if (op.op === "create") {
          if (!st.created || stampCmp(stamp, st.created.stamp) > 0) {
            st.created = { stamp, kind: op.kind };
          }
        } else if (op.op === "delete") {
          if (!st.deleted || stampCmp(stamp, st.deleted) > 0) {
            st.deleted = stamp;
          }
        } else if (op.op === "set") {
          if (op.key.startsWith("_")) continue;
          const prev = st.props.get(op.key);
          if (!prev || stampCmp(stamp, prev.stamp) > 0) {
            st.props.set(op.key, { stamp, value: syncValueToDocValue(op.value) });
          }
        }
      }
    }

    const entities = new Map<string, Entity>();
    for (const [id, st] of states) {
      if (!st.created) continue;
      if (st.deleted && stampCmp(st.created.stamp, st.deleted) <= 0) continue;
      const props: Record<string, Value> = {};
      for (const [k, p] of st.props) {
        if (!st.deleted || stampCmp(p.stamp, st.deleted) > 0) {
          props[k] = p.value;
        }
      }
      entities.set(id, { id, kind: st.created.kind, props });
    }

    const presence = Array.from(presenceMap.values()).sort((a, b) => a.peer - b.peer);
    return { entities, presence };
  }
}

export function formatPresenceName(peer: number, colorIndex: number, label: string): string {
  return `${PRESENCE_PREFIX}${peer}:${colorIndex}:${label}`;
}

export function parsePresenceName(name: string): PresencePeer | null {
  if (!name.startsWith(PRESENCE_PREFIX)) return null;
  const rest = name.slice(PRESENCE_PREFIX.length);
  const parts = rest.split(":");
  if (parts.length < 3) return null;
  const peer = Number.parseInt(parts[0]!, 10);
  const colorIndex = Number.parseInt(parts[1]!, 10);
  const label = parts.slice(2).join(":");
  if (!Number.isFinite(peer) || !Number.isFinite(colorIndex) || !label) return null;
  return { peer, colorIndex, label };
}

export function docValueToSyncValue(v: Value): SyncValue {
  if (typeof v === "number") return { t: "num", v };
  if (typeof v === "string") return { t: "text", v };
  if (typeof v === "boolean") return { t: "bool", v };
  if (isRefValue(v)) return { t: "ref", v: v.ref };
  return { t: "list", v: v.map(docValueToSyncValue) };
}

export function syncValueToDocValue(v: SyncValue): Value {
  switch (v.t) {
    case "num":
      return v.v;
    case "text":
      return v.v;
    case "bool":
      return v.v;
    case "ref":
      return { ref: v.v };
    case "list":
      return v.v.map(syncValueToDocValue);
  }
}

export function docOpsToSyncOps(ops: readonly DocOp[]): SyncOp[] {
  const out: SyncOp[] = [];
  for (const op of ops) {
    if (op.op === "create") {
      out.push({ op: "create", name: op.id, kind: op.kind });
      out.push({ op: "set", name: op.id, key: "_name", value: { t: "text", v: op.id } });
      out.push({ op: "set", name: op.id, key: "_schema", value: { t: "num", v: 4 } });
      if (op.props) {
        for (const [k, v] of Object.entries(op.props)) {
          if (k.startsWith("_")) continue;
          out.push({ op: "set", name: op.id, key: k, value: docValueToSyncValue(v) });
        }
      }
    } else if (op.op === "set") {
      if (op.key.startsWith("_")) continue;
      out.push({ op: "set", name: op.id, key: op.key, value: docValueToSyncValue(op.value) });
    } else if (op.op === "delete") {
      out.push({ op: "delete", name: op.id });
    }
  }
  return out;
}

function strictValueEqual(a: Value | undefined, b: Value | undefined): boolean {
  if (Object.is(a, b)) return true;
  if (a === undefined || b === undefined) return false;
  if (typeof a !== typeof b) return false;
  if (isRefValue(a) && isRefValue(b)) {
    return a.ref === b.ref;
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!strictValueEqual(a[i], b[i])) return false;
    }
    return true;
  }
  return false;
}

/**
 * Computes a single batched list of `DocOp`s transforming `before` into `after`.
 * Deletes precede creates so kind replacements and prop removals apply cleanly in one wasm call.
 */
export function diffEntitiesToDocOps(
  before: ReadonlyMap<string, Entity>,
  after: ReadonlyMap<string, Entity>,
): DocOp[] {
  const deletes: DocOp[] = [];
  const creates: DocOp[] = [];
  const sets: DocOp[] = [];

  for (const [id, prev] of before) {
    const next = after.get(id);
    if (!next) {
      deletes.push({ op: "delete", id });
      continue;
    }
    const lostProp = Object.keys(prev.props).some((k) => !Object.prototype.hasOwnProperty.call(next.props, k));
    if (prev.kind !== next.kind || lostProp) {
      deletes.push({ op: "delete", id });
      creates.push({ op: "create", id, kind: next.kind, props: { ...next.props } });
      continue;
    }
    for (const [k, v] of Object.entries(next.props)) {
      if (!Object.prototype.hasOwnProperty.call(prev.props, k) || !strictValueEqual(prev.props[k], v)) {
        sets.push({ op: "set", id, key: k, value: v });
      }
    }
  }

  for (const [id, next] of after) {
    if (!before.has(id)) {
      creates.push({ op: "create", id, kind: next.kind, props: { ...next.props } });
    }
  }

  return [...deletes, ...creates, ...sets];
}
