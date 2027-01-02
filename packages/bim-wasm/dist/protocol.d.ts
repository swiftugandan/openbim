/**
 * Typed request/response protocol for the stateless `bim-wasm` compute Web Worker bridge.
 *
 * Requires NO `SharedArrayBuffer` and NO `COOP`/`COEP` headers (`crossOriginIsolated` may be
 * `false`). Heavy results are returned as transferable `ArrayBuffer`s (zero-copy ownership transfer
 * back to the main thread).
 */
export type SheetFormat = "svg" | "dxf" | "pdf";
export type ViewExportFormat = "svg" | "dxf" | "pdf";
export type ModelExportFormat = "ifc" | "IFC4X3_ADD2" | "ifcjson" | "gltf" | "glb" | "glb_base64" | "gbxml";
export type IfcImportFormat = "auto" | "ifc" | "ifcjson";
export interface WorkerInitRequest {
    readonly type: "init";
    readonly id: number;
    readonly wasmUrl?: string;
    readonly wasmBytes?: ArrayBuffer;
    readonly snapshotOps?: string;
}
export interface WorkerSyncRequest {
    readonly type: "sync";
    readonly id: number;
    readonly opsJson?: string;
    readonly snapshotOps?: string;
    readonly phaseId?: string | null;
    readonly optionId?: string | null;
    readonly visibilityJson?: string;
}
export interface WorkerComposeSheetRequest {
    readonly type: "composeSheet";
    readonly id: number;
    readonly specJson: string;
    readonly format: SheetFormat;
    readonly fonts?: ArrayBuffer[];
    readonly snapshotOps?: string;
}
export interface WorkerExportModelRequest {
    readonly type: "exportModel";
    readonly id: number;
    readonly format: ModelExportFormat;
    readonly snapshotOps?: string;
}
export interface WorkerExportViewRequest {
    readonly type: "exportView";
    readonly id: number;
    readonly view: string;
    readonly format: ViewExportFormat;
    readonly snapshotOps?: string;
}
export interface WorkerImportIfcRequest {
    readonly type: "importIfc";
    readonly id: number;
    readonly data: ArrayBuffer;
    readonly format?: IfcImportFormat;
    readonly snapshotOps?: string;
}
export interface WorkerRouteSystemRequest {
    readonly type: "routeSystem";
    readonly id: number;
    readonly systemId: string;
    readonly optsJson?: string;
    readonly snapshotOps?: string;
}
export interface WorkerSolveRequest {
    readonly type: "solve";
    readonly id: number;
    readonly trade: string;
    readonly snapshotOps?: string;
}
export interface WorkerValidateRequest {
    readonly type: "validate";
    readonly id: number;
    readonly standard: string;
    readonly snapshotOps?: string;
}
export interface WorkerSpatialQueryRequest {
    readonly type: "spatialQuery";
    readonly id: number;
    readonly queryJson: string;
    readonly snapshotOps?: string;
}
export interface WorkerSketchBatchRequest {
    readonly type: "applySketchBatch";
    readonly id: number;
    readonly sketchJson: string;
    readonly dryRun?: boolean;
    readonly snapshotOps?: string;
}
export interface WorkerCancelRequest {
    readonly type: "cancel";
    readonly id: number;
}
export type WorkerRequest = WorkerInitRequest | WorkerSyncRequest | WorkerComposeSheetRequest | WorkerExportModelRequest | WorkerExportViewRequest | WorkerImportIfcRequest | WorkerRouteSystemRequest | WorkerSolveRequest | WorkerValidateRequest | WorkerSpatialQueryRequest | WorkerSketchBatchRequest | WorkerCancelRequest;
export interface WorkerReadyResponse {
    readonly type: "ready";
    readonly id: number;
    readonly hash?: string;
    readonly generation?: number;
}
export interface WorkerResultResponse {
    readonly type: "result";
    readonly id: number;
    readonly buffer: ArrayBuffer;
    readonly mimeType: string;
    readonly hash?: string;
    readonly generation?: number;
    /** Present on mutating ops (`importIfc`, `applySketchBatch`, mutating `routeSystem`) so the main thread can mirror state. */
    readonly opsJson?: string;
}
export interface WorkerErrorResponse {
    readonly type: "error";
    readonly id: number;
    readonly message: string;
    readonly code: "cancelled" | "error";
}
export type WorkerResponse = WorkerReadyResponse | WorkerResultResponse | WorkerErrorResponse;
export interface ComputeBufferResult {
    readonly buffer: ArrayBuffer;
    readonly mimeType: string;
    readonly hash?: string;
    readonly generation?: number;
    readonly opsJson?: string;
}
export interface ComputeRequestOptions {
    readonly snapshotOps?: string;
    readonly signal?: AbortSignal;
}
export interface ComposeSheetOptions extends ComputeRequestOptions {
    readonly fonts?: Uint8Array[];
}
export interface ImportIfcOptions extends ComputeRequestOptions {
    readonly format?: IfcImportFormat;
}
export interface RouteSystemOptions extends ComputeRequestOptions {
    readonly optsJson?: string;
}
export interface SketchBatchOptions extends ComputeRequestOptions {
    readonly dryRun?: boolean;
}
