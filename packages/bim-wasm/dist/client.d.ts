/**
 * Main-thread typed client for the stateless `bim-wasm` compute Web Worker bridge.
 *
 * Requires NO `SharedArrayBuffer` and NO `COOP`/`COEP` headers.
 */
import type { ComposeSheetOptions, ComputeBufferResult, ComputeRequestOptions, ImportIfcOptions, ModelExportFormat, RouteSystemOptions, SheetFormat, SketchBatchOptions, ViewExportFormat } from "./protocol.js";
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
export declare class ComputeWorkerClient {
    private readonly worker;
    private readonly ownsWorker;
    private readonly opts;
    private readonly pending;
    private nextId;
    private terminated;
    constructor(workerOrUrl?: Worker | string | URL, opts?: ComputeWorkerClientOptions);
    private readonly onMessage;
    private readonly onError;
    private send;
    private sendForResult;
    init(snapshotOps?: string, signal?: AbortSignal): Promise<{
        hash?: string;
        generation?: number;
    }>;
    sync(delta: SyncStateOptions): Promise<{
        hash?: string;
        generation?: number;
    }>;
    composeSheet(specJson: string, format: SheetFormat, opts?: ComposeSheetOptions): Promise<ComputeBufferResult>;
    exportModel(format: ModelExportFormat, opts?: ComputeRequestOptions): Promise<ComputeBufferResult>;
    exportView(view: string, format: ViewExportFormat, opts?: ComputeRequestOptions): Promise<ComputeBufferResult>;
    importIfc(data: ArrayBuffer | Uint8Array | string, opts?: ImportIfcOptions): Promise<ComputeBufferResult>;
    routeSystem(systemId: string, opts?: RouteSystemOptions): Promise<ComputeBufferResult>;
    solve(trade: string, opts?: ComputeRequestOptions): Promise<ComputeBufferResult>;
    validate(standard: string, opts?: ComputeRequestOptions): Promise<ComputeBufferResult>;
    spatialQuery(queryJson: string, opts?: ComputeRequestOptions): Promise<ComputeBufferResult>;
    applySketchBatch(sketchJson: string, opts?: SketchBatchOptions): Promise<ComputeBufferResult>;
    cancel(id: number): void;
    terminate(): void;
}
