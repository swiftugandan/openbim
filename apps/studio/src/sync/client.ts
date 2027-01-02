// Persistent WebSocket sync client speaking `bim sync serve`'s BIMS v3 protocol:
// - Accepts both `wss://` (TLS + in-protocol Hello token auth) and `ws://` (local dev/tests)
// - Initial handshake: Hello { peer, token?, branch, mode, summary, horizon } -> Delta | CheckpointReset -> Push -> Ack
// - Handles AuthError (401/403) without retry loop and surfaces it in auth-dialog
// - Handles CheckpointReset(snapshot, ops) by resetting base state to VV_c and rebasing only post-VV_c local ops
// - Fetches BranchList / receives BranchRefs to drive branch-picker
// - Real-time server-pushed OpsBroadcast, ephemeral PresenceUpdate, and CatalogManifest/CatalogBlob

import type { StudioStore } from "../state/store";
import type { DocOp, SyncAuthConfig } from "../state/types";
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
  private readonly token: string | null;
  private readonly branch: string;
  private readonly mode: "live" | "one-shot";
  private readonly store: StudioStore;
  private readonly benchMode: boolean;
  private readonly identity: { peer: number; colorIndex: number; label: string };
  private readonly opLog = new SyncOpLog();

  private initialSynced = false;
  private checkpointResetPending = false;
  private authRejected = false;
  private disposed = false;
  private retryTimer = 0;
  private ws: WebSocket | null = null;
  private phase: "closed" | "delta" | "ack" | "live" = "closed";
  private pendingHandshakeOps: StampedOp[] = [];
  private pendingLocalOps: StampedOp[] = [];
  private connectStartMs = 0;
  private lastLoadMs = 0;

  constructor(
    urlOrConfig: string | SyncAuthConfig,
    store: StudioStore,
    benchMode: boolean,
  ) {
    if (typeof urlOrConfig === "string") {
      const params =
        typeof window !== "undefined" ? new URLSearchParams(window.location.search) : null;
      this.url = urlOrConfig;
      this.token = params?.get("token") || null;
      this.branch = params?.get("branch")?.trim() || "main";
      this.mode = params?.get("mode") === "one-shot" ? "one-shot" : "live";
    } else {
      this.url = urlOrConfig.url.trim();
      this.token = urlOrConfig.token?.trim() || null;
      this.branch = urlOrConfig.branch.trim() || "main";
      this.mode = urlOrConfig.mode;
    }
    this.store = store;
    this.benchMode = benchMode;
    this.identity = pickPeerIdentity(this.url);
  }

  getLoadMs(): number {
    return this.lastLoadMs;
  }

  getBranch(): string {
    return this.branch;
  }

  getUrl(): string {
    return this.url;
  }

  requestBranches(): void {
    if (this.phase === "live" && this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(encodeMessage({ type: "branchList" }));
    }
  }

  start(): void {
    const lower = this.url.toLowerCase();
    if (!lower.startsWith("wss://") && !lower.startsWith("ws://")) {
      const msg = `Unsupported sync URL: ${this.url} (expected wss:// or ws://)`;
      this.store.setAuthError({ message: msg });
      this.store.setSyncStatus("error", msg);
      return;
    }

    this.authRejected = false;
    this.store.setAuthError(null);
    this.store.setActiveBranchState(this.branch);
    this.store.setSyncConfig({
      url: this.url,
      token: this.token ?? undefined,
      branch: this.branch,
      mode: this.mode,
    });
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
    if (this.disposed || this.authRejected) return;
    if (this.retryTimer !== 0) {
      window.clearTimeout(this.retryTimer);
      this.retryTimer = 0;
    }

    this.connectStartMs = performance.now();
    this.phase = "delta";
    this.pendingHandshakeOps = [];

    let ws: WebSocket;
    try {
      ws = new WebSocket(this.url);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.store.setAuthError({ message: msg });
      this.store.setSyncStatus("error", `Sync error: ${msg}`);
      return;
    }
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
          token: this.token,
          branch: this.branch,
          mode: this.mode,
          summary: this.opLog.summary(),
          horizon: this.opLog.horizon,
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

        if (msg.type === "authError") {
          this.authRejected = true;
          this.store.setAuthError({ code: msg.code, message: msg.message });
          this.store.setSyncStatus("error", `Auth error ${msg.code}: ${msg.message}`);
          this.store.setAuthDialogOpen(true);
          try {
            ws.close();
          } catch {
            // Ignore close errors.
          }
          return;
        }

        if (msg.type === "error") {
          throw new Error(msg.message);
        }

        if (this.phase === "delta") {
          if (msg.type === "checkpointReset") {
            const rebasedLocal = this.opLog.resetFromCheckpoint(msg.snapshot, msg.ops);
            this.checkpointResetPending = true;
            this.pendingHandshakeOps = [];
            this.pendingLocalOps = [];
            this.phase = "ack";
            ws.send(encodeMessage({ type: "push", ops: rebasedLocal }));
            const vvText = Array.from(msg.snapshot.vv.entries())
              .map(([p, c]) => `${p}:${c}`)
              .join(", ");
            this.store.setCheckpointResetNotice(
              `Checkpoint reset applied at horizon VV_c (${vvText || "empty"})`,
            );
            return;
          }
          if (msg.type !== "delta") {
            throw new Error(`expected Delta or CheckpointReset, got ${msg.type}`);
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
          this.store.setAuthError(null);
          if (this.checkpointResetPending) {
            this.checkpointResetPending = false;
            if (collected.length > 0) this.opLog.insertAll(collected);
            const { entities } = this.opLog.materialize();
            this.initialSynced = true;
            const t0 = performance.now();
            this.store.replaceFromSnapshot(entities, !this.benchMode);
            this.lastLoadMs = performance.now() - t0;
          } else {
            this.applyIncomingOps(collected);
          }
          this.store.setSyncStatus("synced");

          if (this.mode === "one-shot") {
            this.disposed = true;
            ws.close();
            return;
          }

          ws.send(encodeMessage({ type: "branchList" }));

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
          case "branchRefs":
            this.store.setBranches(
              msg.branches.map((b) => ({
                name: b.name,
                headRev: b.headRev,
                opCount: b.opCount,
              })),
            );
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
      if (this.disposed || this.ws !== ws || this.authRejected) return;
      this.store.setSyncStatus("error", `Sync error: WebSocket connection failed (${this.url})`);
    });

    ws.addEventListener("close", () => {
      if (this.ws === ws) {
        this.ws = null;
        this.phase = "closed";
      }
      if (this.disposed || this.authRejected) return;
      if (this.benchMode && this.initialSynced && this.store.getElementCount() > 0) {
        return;
      }
      this.scheduleReconnect();
    });
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.authRejected || this.retryTimer !== 0) return;
    this.retryTimer = window.setTimeout(() => {
      this.retryTimer = 0;
      if (!this.disposed && !this.authRejected) {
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
