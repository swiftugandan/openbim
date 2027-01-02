/**
 * Studio bridge to the stateless `bim-wasm` compute Web Worker (`packages/bim-wasm/dist`).
 *
 * Requires NO `SharedArrayBuffer` and NO `COOP`/`COEP` headers (`crossOriginIsolated` may be
 * `false`). All heavy exports (`exportModel`, `exportView`, `composeSheet`), `routeSystem("all")`,
 * trade solves (`energy`, `carbon`, `cost_schedule`, `struct`, `mep`, `arch`), `validate`,
 * sketch batches, and `IFC4X3_ADD2` imports run off the main thread and transfer `ArrayBuffer`s.
 */

import {
  ComputeWorkerClient,
  type ComposeSheetOptions,
  type ComputeBufferResult,
  type IfcImportFormat,
  type ModelExportFormat,
  type SheetFormat,
  type ViewExportFormat,
} from "bim-wasm-client";

const decoder = new TextDecoder();

export class StudioWorkerBridge {
  private client: ComputeWorkerClient | null = null;
  private initPromise: Promise<void> | null = null;
  private syncedKey = "";
  private disposed = false;

  private ensureClient(): ComputeWorkerClient {
    if (this.disposed) {
      throw new Error("compute worker bridge disposed");
    }
    if (!this.client) {
      const worker = new Worker(
        new URL("../../../../packages/bim-wasm/dist/worker.js", import.meta.url),
        { type: "module" },
      );
      this.client = new ComputeWorkerClient(worker);
    }
    return this.client;
  }

  async ensureSynced(snapshotKey: string, getSnapshotOps: () => string): Promise<ComputeWorkerClient> {
    const client = this.ensureClient();
    if (!this.initPromise) {
      const snapshot = getSnapshotOps();
      this.syncedKey = snapshotKey;
      this.initPromise = client
        .init(snapshot)
        .then(() => undefined)
        .catch((err: unknown) => {
          this.initPromise = null;
          this.syncedKey = "";
          throw err;
        });
      await this.initPromise;
      return client;
    }
    await this.initPromise;
    if (this.syncedKey !== snapshotKey) {
      const snapshot = getSnapshotOps();
      await client.sync({ snapshotOps: snapshot });
      this.syncedKey = snapshotKey;
    }
    return client;
  }

  async syncPhase(
    snapshotKey: string,
    getSnapshotOps: () => string,
    phaseId: string | null,
    optionId: string | null,
  ): Promise<void> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    await client.sync({ phaseId, optionId });
  }

  async solve<T = Record<string, unknown>>(
    trade: string,
    snapshotKey: string,
    getSnapshotOps: () => string,
  ): Promise<T> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    const res = await client.solve(trade);
    return JSON.parse(decoder.decode(res.buffer)) as T;
  }

  async validate(
    standard: string,
    snapshotKey: string,
    getSnapshotOps: () => string,
  ): Promise<string> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    const res = await client.validate(standard);
    return decoder.decode(res.buffer);
  }

  async routeSystem(
    systemId: string,
    snapshotKey: string,
    getSnapshotOps: () => string,
    optsJson?: string,
  ): Promise<ComputeBufferResult> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    return client.routeSystem(systemId, { optsJson });
  }

  async composeSheet(
    specJson: string,
    format: SheetFormat,
    snapshotKey: string,
    getSnapshotOps: () => string,
    opts?: ComposeSheetOptions,
  ): Promise<ComputeBufferResult> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    return client.composeSheet(specJson, format, opts);
  }

  async exportModel(
    format: ModelExportFormat,
    snapshotKey: string,
    getSnapshotOps: () => string,
  ): Promise<ComputeBufferResult> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    return client.exportModel(format);
  }

  async exportView(
    view: string,
    format: ViewExportFormat,
    snapshotKey: string,
    getSnapshotOps: () => string,
  ): Promise<ComputeBufferResult> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    return client.exportView(view, format);
  }

  async importIfc(
    data: ArrayBuffer | Uint8Array | string,
    format: IfcImportFormat,
    snapshotKey: string,
    getSnapshotOps: () => string,
  ): Promise<ComputeBufferResult> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    return client.importIfc(data, { format });
  }

  async applySketchBatch(
    sketchJson: string,
    snapshotKey: string,
    getSnapshotOps: () => string,
    dryRun?: boolean,
  ): Promise<ComputeBufferResult> {
    const client = await this.ensureSynced(snapshotKey, getSnapshotOps);
    return client.applySketchBatch(sketchJson, { dryRun });
  }

  invalidate(): void {
    this.syncedKey = "";
  }

  dispose(): void {
    this.disposed = true;
    this.client?.terminate();
    this.client = null;
    this.initPromise = null;
  }
}
