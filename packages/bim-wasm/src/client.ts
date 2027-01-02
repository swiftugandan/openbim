/**
 * Main-thread typed client for the stateless `bim-wasm` compute Web Worker bridge.
 *
 * Requires NO `SharedArrayBuffer` and NO `COOP`/`COEP` headers.
 */

import type {
  ComposeSheetOptions,
  ComputeBufferResult,
  ComputeRequestOptions,
  ImportIfcOptions,
  ModelExportFormat,
  RouteSystemOptions,
  SheetFormat,
  SketchBatchOptions,
  ViewExportFormat,
  WorkerRequest,
  WorkerResponse,
} from "./protocol.js";

interface PendingRequest {
  resolve: (resp: WorkerResponse) => void;
  reject: (err: Error) => void;
  cleanupAbort?: () => void;
}

function makeAbortError(reason?: unknown): Error {
  const err = new Error(
    typeof reason === "string" ? reason : "compute worker request aborted",
  );
  err.name = "AbortError";
  return err;
}

/** Copies bytes into a fresh standalone ArrayBuffer so WASM linear memory is never detached. */
function cloneToTransferableBuffer(data: ArrayBuffer | Uint8Array | string): ArrayBuffer {
  if (typeof data === "string") {
    return new TextEncoder().encode(data).buffer;
  }
  if (data instanceof Uint8Array) {
    const copy = new Uint8Array(data.byteLength);
    copy.set(data);
    return copy.buffer;
  }
  return data.slice(0);
}

export interface ComputeWorkerClientOptions {
  readonly wasmUrl?: string;
  readonly wasmBytes?: ArrayBuffer;
}

export interface SyncStateOptions {
  readonly opsJson?: string;
  readonly snapshotOps?: string;
  readonly phaseId?: string | null;
  readonly optionId?: string | null;
  readonly visibilityJson?: string;
  readonly signal?: AbortSignal;
}

export class ComputeWorkerClient {
  private readonly worker: Worker;
  private readonly ownsWorker: boolean;
  private readonly opts: ComputeWorkerClientOptions;
  private readonly pending = new Map<number, PendingRequest>();
  private nextId = 1;
  private terminated = false;

  constructor(
    workerOrUrl?: Worker | string | URL,
    opts: ComputeWorkerClientOptions = {},
  ) {
    this.opts = opts;
    if (workerOrUrl instanceof Worker) {
      this.worker = workerOrUrl;
      this.ownsWorker = false;
    } else {
      const url =
        workerOrUrl ?? new URL("./worker.js", import.meta.url);
      this.worker = new Worker(url, { type: "module" });
      this.ownsWorker = true;
    }
    this.worker.addEventListener("message", this.onMessage);
    this.worker.addEventListener("error", this.onError);
  }

  private readonly onMessage = (event: MessageEvent<WorkerResponse>): void => {
    const msg = event.data;
    const entry = this.pending.get(msg.id);
    if (!entry) return;
    this.pending.delete(msg.id);
    entry.cleanupAbort?.();
    if (msg.type === "error") {
      const err = new Error(msg.message);
      err.name = msg.code === "cancelled" ? "AbortError" : "Error";
      entry.reject(err);
      return;
    }
    entry.resolve(msg);
  };

  private readonly onError = (event: ErrorEvent): void => {
    const err = new Error(event.message || "compute worker error");
    for (const [id, entry] of this.pending) {
      this.pending.delete(id);
      entry.cleanupAbort?.();
      entry.reject(err);
    }
  };

  private send(
    build: (id: number) => WorkerRequest,
    transfer: Transferable[] = [],
    signal?: AbortSignal,
  ): Promise<WorkerResponse> {
    if (this.terminated) {
      return Promise.reject(new Error("compute worker has been terminated"));
    }
    if (signal?.aborted) {
      return Promise.reject(makeAbortError(signal.reason));
    }
    const id = this.nextId++;
    const req = build(id);
    return new Promise<WorkerResponse>((resolve, reject) => {
      let cleanupAbort: (() => void) | undefined;
      if (signal) {
        const onAbort = (): void => {
          const entry = this.pending.get(id);
          if (!entry) return;
          this.pending.delete(id);
          this.worker.postMessage({ type: "cancel", id } satisfies WorkerRequest);
          entry.reject(makeAbortError(signal.reason));
        };
        signal.addEventListener("abort", onAbort, { once: true });
        cleanupAbort = () => signal.removeEventListener("abort", onAbort);
      }
      this.pending.set(id, { resolve, reject, cleanupAbort });
      this.worker.postMessage(req, transfer);
    });
  }

  private async sendForResult(
    build: (id: number) => WorkerRequest,
    transfer: Transferable[] = [],
    signal?: AbortSignal,
  ): Promise<ComputeBufferResult> {
    const resp = await this.send(build, transfer, signal);
    if (resp.type !== "result") {
      throw new Error(`unexpected worker response type: ${resp.type}`);
    }
    return {
      buffer: resp.buffer,
      mimeType: resp.mimeType,
      hash: resp.hash,
      generation: resp.generation,
      opsJson: resp.opsJson,
    };
  }

  async init(
    snapshotOps?: string,
    signal?: AbortSignal,
  ): Promise<{ hash?: string; generation?: number }> {
    const wasmBytes = this.opts.wasmBytes
      ? this.opts.wasmBytes.slice(0)
      : undefined;
    const transfer: Transferable[] = wasmBytes ? [wasmBytes] : [];
    const resp = await this.send(
      (id) => ({
        type: "init",
        id,
        wasmUrl: this.opts.wasmUrl,
        wasmBytes,
        snapshotOps,
      }),
      transfer,
      signal,
    );
    if (resp.type !== "ready") {
      throw new Error(`unexpected init response type: ${resp.type}`);
    }
    return { hash: resp.hash, generation: resp.generation };
  }

  async sync(
    delta: SyncStateOptions,
  ): Promise<{ hash?: string; generation?: number }> {
    const resp = await this.send(
      (id) => ({
        type: "sync",
        id,
        opsJson: delta.opsJson,
        snapshotOps: delta.snapshotOps,
        phaseId: delta.phaseId,
        optionId: delta.optionId,
        visibilityJson: delta.visibilityJson,
      }),
      [],
      delta.signal,
    );
    if (resp.type !== "ready") {
      throw new Error(`unexpected sync response type: ${resp.type}`);
    }
    return { hash: resp.hash, generation: resp.generation };
  }

  composeSheet(
    specJson: string,
    format: SheetFormat,
    opts: ComposeSheetOptions = {},
  ): Promise<ComputeBufferResult> {
    const fonts = opts.fonts?.map(cloneToTransferableBuffer);
    const transfer: Transferable[] = fonts ? [...fonts] : [];
    return this.sendForResult(
      (id) => ({
        type: "composeSheet",
        id,
        specJson,
        format,
        fonts,
        snapshotOps: opts.snapshotOps,
      }),
      transfer,
      opts.signal,
    );
  }

  exportModel(
    format: ModelExportFormat,
    opts: ComputeRequestOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "exportModel",
        id,
        format,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  exportView(
    view: string,
    format: ViewExportFormat,
    opts: ComputeRequestOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "exportView",
        id,
        view,
        format,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  importIfc(
    data: ArrayBuffer | Uint8Array | string,
    opts: ImportIfcOptions = {},
  ): Promise<ComputeBufferResult> {
    const buf = cloneToTransferableBuffer(data);
    return this.sendForResult(
      (id) => ({
        type: "importIfc",
        id,
        data: buf,
        format: opts.format,
        snapshotOps: opts.snapshotOps,
      }),
      [buf],
      opts.signal,
    );
  }

  routeSystem(
    systemId: string,
    opts: RouteSystemOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "routeSystem",
        id,
        systemId,
        optsJson: opts.optsJson,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  solve(
    trade: string,
    opts: ComputeRequestOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "solve",
        id,
        trade,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  validate(
    standard: string,
    opts: ComputeRequestOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "validate",
        id,
        standard,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  spatialQuery(
    queryJson: string,
    opts: ComputeRequestOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "spatialQuery",
        id,
        queryJson,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  applySketchBatch(
    sketchJson: string,
    opts: SketchBatchOptions = {},
  ): Promise<ComputeBufferResult> {
    return this.sendForResult(
      (id) => ({
        type: "applySketchBatch",
        id,
        sketchJson,
        dryRun: opts.dryRun,
        snapshotOps: opts.snapshotOps,
      }),
      [],
      opts.signal,
    );
  }

  cancel(id: number): void {
    const entry = this.pending.get(id);
    if (entry) {
      this.pending.delete(id);
      entry.cleanupAbort?.();
      entry.reject(makeAbortError("cancelled"));
    }
    if (!this.terminated) {
      this.worker.postMessage({ type: "cancel", id } satisfies WorkerRequest);
    }
  }

  terminate(): void {
    if (this.terminated) return;
    this.terminated = true;
    const err = new Error("compute worker terminated");
    for (const [id, entry] of this.pending) {
      this.pending.delete(id);
      entry.cleanupAbort?.();
      entry.reject(err);
    }
    this.worker.removeEventListener("message", this.onMessage);
    this.worker.removeEventListener("error", this.onError);
    if (this.ownsWorker) {
      this.worker.terminate();
    }
  }
}
