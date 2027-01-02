// packages/bim-wasm/src/client.ts
function makeAbortError(reason) {
  const err = new Error(
    typeof reason === "string" ? reason : "compute worker request aborted"
  );
  err.name = "AbortError";
  return err;
}
function cloneToTransferableBuffer(data) {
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
var ComputeWorkerClient = class {
  worker;
  ownsWorker;
  opts;
  pending = /* @__PURE__ */ new Map();
  nextId = 1;
  terminated = false;
  constructor(workerOrUrl, opts = {}) {
    this.opts = opts;
    if (workerOrUrl instanceof Worker) {
      this.worker = workerOrUrl;
      this.ownsWorker = false;
    } else {
      const url = workerOrUrl ?? new URL("./worker.js", import.meta.url);
      this.worker = new Worker(url, { type: "module" });
      this.ownsWorker = true;
    }
    this.worker.addEventListener("message", this.onMessage);
    this.worker.addEventListener("error", this.onError);
  }
  onMessage = (event) => {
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
  onError = (event) => {
    const err = new Error(event.message || "compute worker error");
    for (const [id, entry] of this.pending) {
      this.pending.delete(id);
      entry.cleanupAbort?.();
      entry.reject(err);
    }
  };
  send(build, transfer = [], signal) {
    if (this.terminated) {
      return Promise.reject(new Error("compute worker has been terminated"));
    }
    if (signal?.aborted) {
      return Promise.reject(makeAbortError(signal.reason));
    }
    const id = this.nextId++;
    const req = build(id);
    return new Promise((resolve, reject) => {
      let cleanupAbort;
      if (signal) {
        const onAbort = () => {
          const entry = this.pending.get(id);
          if (!entry) return;
          this.pending.delete(id);
          this.worker.postMessage({ type: "cancel", id });
          entry.reject(makeAbortError(signal.reason));
        };
        signal.addEventListener("abort", onAbort, { once: true });
        cleanupAbort = () => signal.removeEventListener("abort", onAbort);
      }
      this.pending.set(id, { resolve, reject, cleanupAbort });
      this.worker.postMessage(req, transfer);
    });
  }
  async sendForResult(build, transfer = [], signal) {
    const resp = await this.send(build, transfer, signal);
    if (resp.type !== "result") {
      throw new Error(`unexpected worker response type: ${resp.type}`);
    }
    return {
      buffer: resp.buffer,
      mimeType: resp.mimeType,
      hash: resp.hash,
      generation: resp.generation,
      opsJson: resp.opsJson
    };
  }
  async init(snapshotOps, signal) {
    const wasmBytes = this.opts.wasmBytes ? this.opts.wasmBytes.slice(0) : void 0;
    const transfer = wasmBytes ? [wasmBytes] : [];
    const resp = await this.send(
      (id) => ({
        type: "init",
        id,
        wasmUrl: this.opts.wasmUrl,
        wasmBytes,
        snapshotOps
      }),
      transfer,
      signal
    );
    if (resp.type !== "ready") {
      throw new Error(`unexpected init response type: ${resp.type}`);
    }
    return { hash: resp.hash, generation: resp.generation };
  }
  async sync(delta) {
    const resp = await this.send(
      (id) => ({
        type: "sync",
        id,
        opsJson: delta.opsJson,
        snapshotOps: delta.snapshotOps,
        phaseId: delta.phaseId,
        optionId: delta.optionId,
        visibilityJson: delta.visibilityJson
      }),
      [],
      delta.signal
    );
    if (resp.type !== "ready") {
      throw new Error(`unexpected sync response type: ${resp.type}`);
    }
    return { hash: resp.hash, generation: resp.generation };
  }
  composeSheet(specJson, format, opts = {}) {
    const fonts = opts.fonts?.map(cloneToTransferableBuffer);
    const transfer = fonts ? [...fonts] : [];
    return this.sendForResult(
      (id) => ({
        type: "composeSheet",
        id,
        specJson,
        format,
        fonts,
        snapshotOps: opts.snapshotOps
      }),
      transfer,
      opts.signal
    );
  }
  exportModel(format, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "exportModel",
        id,
        format,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  exportView(view, format, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "exportView",
        id,
        view,
        format,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  importIfc(data, opts = {}) {
    const buf = cloneToTransferableBuffer(data);
    return this.sendForResult(
      (id) => ({
        type: "importIfc",
        id,
        data: buf,
        format: opts.format,
        snapshotOps: opts.snapshotOps
      }),
      [buf],
      opts.signal
    );
  }
  routeSystem(systemId, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "routeSystem",
        id,
        systemId,
        optsJson: opts.optsJson,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  solve(trade, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "solve",
        id,
        trade,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  validate(standard, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "validate",
        id,
        standard,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  spatialQuery(queryJson, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "spatialQuery",
        id,
        queryJson,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  applySketchBatch(sketchJson, opts = {}) {
    return this.sendForResult(
      (id) => ({
        type: "applySketchBatch",
        id,
        sketchJson,
        dryRun: opts.dryRun,
        snapshotOps: opts.snapshotOps
      }),
      [],
      opts.signal
    );
  }
  cancel(id) {
    const entry = this.pending.get(id);
    if (entry) {
      this.pending.delete(id);
      entry.cleanupAbort?.();
      entry.reject(makeAbortError("cancelled"));
    }
    if (!this.terminated) {
      this.worker.postMessage({ type: "cancel", id });
    }
  }
  terminate() {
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
};
export {
  ComputeWorkerClient
};
