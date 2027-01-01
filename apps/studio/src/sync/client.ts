// WebSocket sync client speaking `bim sync serve`'s BIMS v1 request-response protocol.
// All incoming ops from Delta/Ack are merged into the local OpLog and applied to StudioStore
// in ONE batched transaction/render. Presence is advertised via tombstone-only Delete ops under
// `__presence__:` so `bim-sync`'s materialized Document, doc.oplog, and content_hash stay untouched.

import type { StudioStore } from "../state/store";
import type { DocOp } from "../state/types";
import {
  type PresencePeer,
  type StampedOp,
  SyncOpLog,
  decodeMessage,
  diffEntitiesToDocOps,
  docOpsToSyncOps,
  encodeMessage,
  formatPresenceName,
} from "./protocol";

const POLL_INTERVAL_MS = 350;
const RETRY_INTERVAL_MS = 1200;

function pickPeerIdentity(url: string): { peer: number; colorIndex: number; label: string } {
  const key = `openbim-sync-peer:${url}`;
  try {
    const raw = sessionStorage.getItem(key);
    if (raw) {
      const parsed = JSON.parse(raw) as { peer?: number; colorIndex?: number; label?: string };
      if (typeof parsed.peer === "number" && parsed.peer > 0 && parsed.label) {
        return {
          peer: parsed.peer >>> 0,
          colorIndex: (parsed.colorIndex ?? 0) % 6,
          label: parsed.label,
        };
      }
    }
  } catch {
    // Ignore storage errors in restricted contexts.
  }

  const buf = new Uint32Array(1);
  if (typeof crypto !== "undefined" && crypto.getRandomValues) {
    crypto.getRandomValues(buf);
  } else {
    buf[0] = Math.floor(Math.random() * 0xfffffff0) + 1;
  }
  const peer = ((buf[0]! >>> 0) || 1) & 0x7fffffff;
  const colorIndex = peer % 6;
  const hex = (peer & 0xff).toString(16).toUpperCase().padStart(2, "0");
  const info = { peer, colorIndex, label: `P${hex}` };
  try {
    sessionStorage.setItem(key, JSON.stringify(info));
  } catch {
    // Ignore storage errors.
  }
  return info;
}

export class SyncClient {
  private readonly url: string;
  private readonly store: StudioStore;
  private readonly benchMode: boolean;
  private readonly identity: { peer: number; colorIndex: number; label: string };
  private readonly opLog = new SyncOpLog();

  private initialSynced = false;
  private announcedPresence = false;
  private inFlight = false;
  private queued = false;
  private disposed = false;
  private pollTimer = 0;
  private activeWs: WebSocket | null = null;
  private lastLoadMs = 0;

  constructor(url: string, store: StudioStore, benchMode: boolean) {
    this.url = url;
    this.store = store;
    this.benchMode = benchMode;
    this.identity = pickPeerIdentity(url);
  }

  getLoadMs(): number {
    return this.lastLoadMs;
  }

  start(): void {
    if (!this.url.toLowerCase().startsWith("ws://")) {
      this.store.setSyncStatus("error", `Unsupported sync URL: ${this.url}`);
      return;
    }

    this.store.setIdTag((this.identity.peer >>> 0).toString(16));
    this.store.setSyncStatus("connecting");
    this.store.setPresence([
      {
        peer: this.identity.peer,
        colorIndex: this.identity.colorIndex,
        label: this.identity.label,
      },
    ]);

    this.store.setOnCommitHook((ops: readonly DocOp[]) => {
      if (this.disposed || ops.length === 0) return;
      const syncOps = docOpsToSyncOps(ops);
      if (syncOps.length === 0) return;
      const stamped = this.opLog.stampLocal(this.identity.peer, syncOps);
      this.opLog.insertAll(stamped);
      this.triggerNow();
    });

    this.triggerNow();
  }

  private triggerNow(): void {
    if (this.disposed) return;
    if (this.pollTimer !== 0) {
      window.clearTimeout(this.pollTimer);
      this.pollTimer = 0;
    }
    if (this.inFlight) {
      this.queued = true;
      return;
    }
    void this.runExchange();
  }

  private scheduleNext(delayMs: number): void {
    if (this.disposed || this.pollTimer !== 0) return;
    // In ?bench=1 mode, pause background polling once the full model is loaded so frame timings are clean.
    if (this.benchMode && this.initialSynced && this.store.getElementCount() > 0) {
      return;
    }
    this.pollTimer = window.setTimeout(() => {
      this.pollTimer = 0;
      if (!this.disposed && !this.inFlight) {
        void this.runExchange();
      }
    }, delayMs);
  }

  private async runExchange(): Promise<void> {
    if (this.disposed || this.inFlight) return;
    this.inFlight = true;
    this.queued = false;

    const exchangeStart = performance.now();
    let ok = false;
    try {
      const received = await this.exchangeOnce();
      ok = true;
      if (this.disposed) return;

      const added = received.length > 0 ? this.opLog.insertAll(received) : 0;
      const shouldApply = !this.initialSynced || added > 0;
      if (shouldApply) {
        const { entities, presence } = this.opLog.materialize();
        this.mergePresence(presence);

        if (!this.initialSynced) {
          this.initialSynced = true;
          const t0 = performance.now();
          this.store.replaceFromSnapshot(entities, !this.benchMode);
          this.lastLoadMs = performance.now() - t0;
          if (!this.benchMode && !this.announcedPresence) {
            this.announcedPresence = true;
            const pName = formatPresenceName(
              this.identity.peer,
              this.identity.colorIndex,
              this.identity.label,
            );
            const pOp = this.opLog.stampLocal(this.identity.peer, [{ op: "delete", name: pName }]);
            this.opLog.insertAll(pOp);
            this.queued = true;
          }
          // eslint-disable-next-line no-console
          if (this.benchMode) {
            console.info(
              `[openbim-bench] synced ${entities.size} entities in ${(performance.now() - exchangeStart).toFixed(1)} ms (wasm load ${this.lastLoadMs.toFixed(1)} ms)`,
            );
          }
        } else {
          const ops = diffEntitiesToDocOps(this.store.getEntitiesMap(), entities);
          if (ops.length > 0) {
            this.store.applyExternalOps(ops, "Remote sync");
          }
        }
      }
      this.store.setSyncStatus("synced");
    } catch (err) {
      if (!this.disposed) {
        const msg = err instanceof Error ? err.message : String(err);
        this.store.setSyncStatus("error", `Sync error: ${msg}`);
      }
    } finally {
      this.inFlight = false;
      this.activeWs = null;
      if (this.queued && !this.disposed) {
        this.queued = false;
        this.scheduleNext(0);
      } else {
        this.scheduleNext(ok ? POLL_INTERVAL_MS : RETRY_INTERVAL_MS);
      }
    }
  }

  private mergePresence(remote: readonly PresencePeer[]): void {
    const byPeer = new Map<number, PresencePeer>();
    byPeer.set(this.identity.peer, {
      peer: this.identity.peer,
      colorIndex: this.identity.colorIndex,
      label: this.identity.label,
    });
    for (const p of remote) {
      byPeer.set(p.peer, p);
    }
    this.store.setPresence(Array.from(byPeer.values()).sort((a, b) => a.peer - b.peer));
  }

  private exchangeOnce(): Promise<StampedOp[]> {
    return new Promise((resolve, reject) => {
      let settled = false;
      let phase: "delta" | "ack" = "delta";
      const collected: StampedOp[] = [];

      const ws = new WebSocket(this.url);
      ws.binaryType = "arraybuffer";
      this.activeWs = ws;

      const fail = (err: Error): void => {
        if (settled) return;
        settled = true;
        try {
          ws.close();
        } catch {
          // Ignore close errors.
        }
        reject(err);
      };

      const finish = (ops: StampedOp[]): void => {
        if (settled) return;
        settled = true;
        try {
          ws.close();
        } catch {
          // Ignore close errors.
        }
        resolve(ops);
      };

      ws.addEventListener("open", () => {
        if (this.disposed) {
          fail(new Error("sync client disposed"));
          return;
        }
        const hello = encodeMessage({
          type: "hello",
          peer: this.identity.peer,
          summary: this.opLog.summary(),
        });
        ws.send(hello);
      });

      ws.addEventListener("message", (ev: MessageEvent) => {
        if (settled) return;
        try {
          if (!(ev.data instanceof ArrayBuffer)) {
            throw new Error("expected binary WebSocket frame");
          }
          const msg = decodeMessage(new Uint8Array(ev.data));
          if (msg.type === "error") {
            throw new Error(msg.message);
          }
          if (phase === "delta") {
            if (msg.type !== "delta") {
              throw new Error(`expected Delta, got ${msg.type}`);
            }
            collected.push(...msg.ops);
            const pushOps = this.opLog.missingFor(msg.summary.vv);
            phase = "ack";
            ws.send(encodeMessage({ type: "push", ops: pushOps }));
          } else {
            if (msg.type !== "ack") {
              throw new Error(`expected Ack, got ${msg.type}`);
            }
            collected.push(...msg.ops);
            finish(collected);
          }
        } catch (err) {
          fail(err instanceof Error ? err : new Error(String(err)));
        }
      });

      ws.addEventListener("error", () => {
        fail(new Error(`WebSocket connection failed (${this.url})`));
      });

      ws.addEventListener("close", () => {
        if (!settled) {
          fail(new Error("sync server closed connection unexpectedly"));
        }
      });
    });
  }

  dispose(): void {
    this.disposed = true;
    this.store.setIdTag(null);
    this.store.setOnCommitHook(null);
    if (this.pollTimer !== 0) {
      window.clearTimeout(this.pollTimer);
      this.pollTimer = 0;
    }
    if (this.activeWs) {
      try {
        this.activeWs.close();
      } catch {
        // Ignore close errors.
      }
      this.activeWs = null;
    }
  }
}
