// Persistent WebSocket sync client speaking `bim sync serve`'s BIMS v2 `Live` protocol:
// - Initial handshake: Hello(Live) -> Delta -> Push -> Ack
// - Real-time server-pushed OpsBroadcast (no polling)
// - Ephemeral connection-scoped PresenceUpdate (zero OpLog tombstones)
// - Automatic CatalogManifest / CatalogBlob arrival populating StudioStore catalogues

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
} from "./protocol";

const RETRY_INTERVAL_MS = 1200;
const utf8Decoder = new TextDecoder("utf-8", { fatal: true });

function pickPeerIdentity(url: string): { peer: number; colorIndex: number; label: string } {
  const urlPeerLabel =
    typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("peer")?.trim() || null : null;
  const key = `openbim-sync-peer:${url}:${urlPeerLabel ?? ""}`;
  try {
    const raw = sessionStorage.getItem(key);
    if (raw) {
      const parsed = JSON.parse(raw) as { peer?: number; colorIndex?: number; label?: string };
      if (typeof parsed.peer === "number" && parsed.peer > 0 && parsed.label) {
        return {
          peer: parsed.peer >>> 0,
          colorIndex: (parsed.colorIndex ?? 0) % 6,
          label: urlPeerLabel ?? parsed.label,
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
  const info = { peer, colorIndex, label: urlPeerLabel ?? `P${hex}` };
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
  private disposed = false;
  private retryTimer = 0;
  private ws: WebSocket | null = null;
  private phase: "closed" | "delta" | "ack" | "live" = "closed";
  private pendingHandshakeOps: StampedOp[] = [];
  private pendingLocalOps: StampedOp[] = [];
  private connectStartMs = 0;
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
      if (this.phase === "live" && this.ws && this.ws.readyState === WebSocket.OPEN) {
        this.ws.send(encodeMessage({ type: "push", ops: stamped }));
      } else {
        this.pendingLocalOps.push(...stamped);
      }
    });

    this.connect();
  }

  private connect(): void {
    if (this.disposed) return;
    if (this.retryTimer !== 0) {
      window.clearTimeout(this.retryTimer);
      this.retryTimer = 0;
    }

    this.connectStartMs = performance.now();
    this.phase = "delta";
    this.pendingHandshakeOps = [];

    const ws = new WebSocket(this.url);
    ws.binaryType = "arraybuffer";
    this.ws = ws;

    ws.addEventListener("open", () => {
      if (this.disposed || this.ws !== ws) {
        ws.close();
        return;
      }
      ws.send(
        encodeMessage({
          type: "hello",
          peer: this.identity.peer,
          mode: "live",
          summary: this.opLog.summary(),
        }),
      );
    });

    ws.addEventListener("message", (ev: MessageEvent) => {
      if (this.disposed || this.ws !== ws) return;
      try {
        if (!(ev.data instanceof ArrayBuffer)) {
          throw new Error("expected binary WebSocket frame");
        }
        const msg = decodeMessage(new Uint8Array(ev.data));
        if (msg.type === "error") {
          throw new Error(msg.message);
        }

        if (this.phase === "delta") {
          if (msg.type !== "delta") {
            throw new Error(`expected Delta, got ${msg.type}`);
          }
          this.pendingHandshakeOps.push(...msg.ops);
          const pushOps = this.opLog.missingFor(msg.summary.vv);
          this.pendingLocalOps = [];
          this.phase = "ack";
          ws.send(encodeMessage({ type: "push", ops: pushOps }));
          return;
        }

        if (this.phase === "ack") {
          if (msg.type !== "ack") {
            throw new Error(`expected Ack, got ${msg.type}`);
          }
          this.pendingHandshakeOps.push(...msg.ops);
          const collected = this.pendingHandshakeOps;
          this.pendingHandshakeOps = [];
          this.phase = "live";
          this.applyIncomingOps(collected);
          this.store.setSyncStatus("synced");

          if (!this.benchMode) {
            ws.send(
              encodeMessage({
                type: "presenceUpdate",
                peers: [
                  {
                    peer: this.identity.peer,
                    label: this.identity.label,
                    colorIndex: this.identity.colorIndex,
                  },
                ],
              }),
            );
          }

          if (this.pendingLocalOps.length > 0) {
            const queued = this.pendingLocalOps;
            this.pendingLocalOps = [];
            ws.send(encodeMessage({ type: "push", ops: queued }));
          }
          return;
        }

        // Persistent Live session messages:
        switch (msg.type) {
          case "opsBroadcast":
            this.applyIncomingOps(msg.ops);
            break;
          case "ack":
            if (msg.ops.length > 0) {
              this.applyIncomingOps(msg.ops);
            }
            break;
          case "presenceUpdate":
            this.applyPresence(msg.peers);
            break;
          case "catalogManifest":
            // Server follows immediately with CatalogBlob frames.
            break;
          case "catalogBlob": {
            const text = utf8Decoder.decode(msg.data);
            this.store.importCatalogJson(text, `${msg.name}/catalog.json`);
            break;
          }
          default:
            break;
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        this.store.setSyncStatus("error", `Sync error: ${msg}`);
        try {
          ws.close();
        } catch {
          // Ignore close errors.
        }
      }
    });

    ws.addEventListener("error", () => {
      if (this.disposed || this.ws !== ws) return;
      this.store.setSyncStatus("error", `Sync error: WebSocket connection failed (${this.url})`);
    });

    ws.addEventListener("close", () => {
      if (this.ws === ws) {
        this.ws = null;
        this.phase = "closed";
      }
      if (this.disposed) return;
      if (this.benchMode && this.initialSynced && this.store.getElementCount() > 0) {
        return;
      }
      this.scheduleReconnect();
    });
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.retryTimer !== 0) return;
    this.retryTimer = window.setTimeout(() => {
      this.retryTimer = 0;
      if (!this.disposed) {
        this.connect();
      }
    }, RETRY_INTERVAL_MS);
  }

  private applyIncomingOps(received: readonly StampedOp[]): void {
    const added = received.length > 0 ? this.opLog.insertAll(received) : 0;
    const shouldApply = !this.initialSynced || added > 0;
    if (!shouldApply) return;

    const { entities } = this.opLog.materialize();
    if (!this.initialSynced) {
      this.initialSynced = true;
      const t0 = performance.now();
      this.store.replaceFromSnapshot(entities, !this.benchMode);
      this.lastLoadMs = performance.now() - t0;
      if (this.benchMode) {
        // eslint-disable-next-line no-console
        console.info(
          `[openbim-bench] synced ${entities.size} entities in ${(performance.now() - this.connectStartMs).toFixed(1)} ms (wasm load ${this.lastLoadMs.toFixed(1)} ms)`,
        );
      }
    } else {
      const ops = diffEntitiesToDocOps(this.store.getEntitiesMap(), entities);
      if (ops.length > 0) {
        this.store.applyExternalOps(ops, "Remote sync");
      }
    }
  }

  private applyPresence(peers: readonly PresencePeer[]): void {
    const sorted = [...peers].sort((a, b) => a.peer - b.peer || a.label.localeCompare(b.label));
    this.store.setPresence(sorted);
  }

  dispose(): void {
    this.disposed = true;
    this.phase = "closed";
    this.store.setIdTag(null);
    this.store.setOnCommitHook(null);
    if (this.retryTimer !== 0) {
      window.clearTimeout(this.retryTimer);
      this.retryTimer = 0;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // Ignore close errors.
      }
      this.ws = null;
    }
  }
}
