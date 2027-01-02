/// <reference lib="webworker" />
/**
 * Dedicated ES-module stateless compute Web Worker hosting its own `bim-wasm` instance.
 *
 * Requires NO `SharedArrayBuffer` and NO `COOP`/`COEP` headers. Executes heavy operations
 * (`composeSheet`, `exportModel`, `exportView`, `importIfc`, `routeSystem`, `solve`, `validate`,
 * `spatialQuery`, `applySketchBatch`) off the main thread and transfers result `ArrayBuffer`s
 * zero-copy back to the main thread.
 */

import initWasm, { Model } from "../pkg-web/bim_wasm.js";
import type { WorkerRequest, WorkerResponse } from "./protocol.js";

const encoder = new TextEncoder();

let wasmReady: Promise<void> | null = null;
let cachedModel: Model | null = null;
const cancelled = new Set<number>();

function toOwnedBuffer(bytes: Uint8Array): ArrayBuffer {
  if (
    bytes.buffer instanceof ArrayBuffer &&
    bytes.byteOffset === 0 &&
    bytes.byteLength === bytes.buffer.byteLength
  ) {
    return bytes.buffer;
  }
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

function encodeUtf8Buffer(text: string): ArrayBuffer {
  return toOwnedBuffer(encoder.encode(text));
}

function decodeBase64ToBuffer(b64: string): ArrayBuffer {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out.buffer;
}

function post(msg: WorkerResponse, transfer?: Transferable[]): void {
  if (transfer && transfer.length > 0) {
    self.postMessage(msg, transfer);
  } else {
    self.postMessage(msg);
  }
}

async function ensureWasm(wasmUrl?: string, wasmBytes?: ArrayBuffer): Promise<void> {
  if (!wasmReady) {
    wasmReady = (async () => {
      if (wasmBytes) {
        await initWasm({ module_or_path: wasmBytes });
      } else if (wasmUrl) {
        await initWasm({ module_or_path: wasmUrl });
      } else {
        await initWasm();
      }
    })().catch((err: unknown) => {
      wasmReady = null;
      throw err;
    });
  }
  await wasmReady;
}

function requireModel(snapshotOps?: string): Model {
  if (snapshotOps !== undefined) {
    const next = Model.fromOps(snapshotOps);
    cachedModel?.free();
    cachedModel = next;
    return next;
  }
  if (!cachedModel) {
    throw new Error("compute worker model not initialized (call init() or pass snapshotOps)");
  }
  return cachedModel;
}

function mimeForSheet(format: "svg" | "dxf" | "pdf"): string {
  switch (format) {
    case "svg":
      return "image/svg+xml;charset=utf-8";
    case "dxf":
      return "application/dxf;charset=utf-8";
    case "pdf":
      return "application/pdf";
  }
}

function mimeForModel(format: string): string {
  switch (format) {
    case "ifc":
    case "IFC4X3_ADD2":
      return "application/x-step;charset=utf-8";
    case "ifcjson":
    case "gltf":
      return "application/json;charset=utf-8";
    case "glb":
      return "model/gltf-binary";
    case "glb_base64":
      return "text/plain;charset=utf-8";
    case "gbxml":
      return "application/xml;charset=utf-8";
    default:
      return "application/octet-stream";
  }
}

async function handleRequest(req: WorkerRequest): Promise<void> {
  if (req.type === "cancel") {
    cancelled.add(req.id);
    return;
  }

  const { id } = req;
  if (cancelled.delete(id)) {
    post({ type: "error", id, code: "cancelled", message: "request cancelled" });
    return;
  }

  try {
    if (req.type === "init") {
      await ensureWasm(req.wasmUrl, req.wasmBytes);
      if (cancelled.delete(id)) {
        post({ type: "error", id, code: "cancelled", message: "request cancelled" });
        return;
      }
      if (req.snapshotOps !== undefined) {
        const m = requireModel(req.snapshotOps);
        post({ type: "ready", id, hash: m.hash(), generation: m.generation() });
      } else {
        post({ type: "ready", id });
      }
      return;
    }

    await ensureWasm();
    if (cancelled.delete(id)) {
      post({ type: "error", id, code: "cancelled", message: "request cancelled" });
      return;
    }

    if (req.type === "sync") {
      const m = requireModel(req.snapshotOps);
      if (req.opsJson !== undefined) {
        m.apply(req.opsJson);
      }
      if (req.visibilityJson !== undefined) {
        m.setVisibility(req.visibilityJson);
      }
      if (req.phaseId !== undefined || req.optionId !== undefined) {
        m.setPhase(req.phaseId ?? null, req.optionId ?? null);
      }
      post({ type: "ready", id, hash: m.hash(), generation: m.generation() });
      return;
    }

    const model = requireModel(req.snapshotOps);
    let buffer: ArrayBuffer;
    let mimeType = "application/json;charset=utf-8";
    let opsJson: string | undefined;

    switch (req.type) {
      case "composeSheet": {
        const fonts = req.fonts?.map((ab) => new Uint8Array(ab));
        const bytes = fonts
          ? model.composeSheet(req.specJson, req.format, fonts)
          : model.composeSheet(req.specJson, req.format);
        // Copy out of WASM linear memory before transferring ownership to the main thread.
        buffer = bytes.slice().buffer;
        mimeType = mimeForSheet(req.format);
        break;
      }
      case "exportModel": {
        if (req.format === "glb") {
          const bytes = model.exportGlb();
          buffer = bytes.slice().buffer;
        } else {
          buffer = encodeUtf8Buffer(model.exportModel(req.format));
        }
        mimeType = mimeForModel(req.format);
        break;
      }
      case "exportView": {
        if (req.format === "pdf") {
          const b64 = model.exportView(req.view, "pdf_base64");
          buffer = decodeBase64ToBuffer(b64);
        } else {
          buffer = encodeUtf8Buffer(model.exportView(req.view, req.format));
        }
        mimeType = mimeForSheet(req.format);
        break;
      }
      case "importIfc": {
        const raw = model.importIfc(new Uint8Array(req.data), req.format ?? "auto");
        const parsed = JSON.parse(raw) as { ops: string };
        opsJson = parsed.ops;
        buffer = encodeUtf8Buffer(raw);
        mimeType = "application/json;charset=utf-8";
        break;
      }
      case "routeSystem": {
        type OpCreate = { op: "create"; id: string; kind: string; props: Record<string, unknown> };
        const beforeParsed = JSON.parse(model.toOps()) as { ops: OpCreate[] };
        const beforeById = new Map<string, OpCreate>();
        for (const o of beforeParsed.ops) {
          beforeById.set(o.id, o);
        }
        const raw = model.routeSystem(req.systemId, req.optsJson);
        const afterParsed = JSON.parse(model.toOps()) as { schema: number; ops: OpCreate[] };
        const deltaOps: Array<Record<string, unknown>> = [];
        for (const o of afterParsed.ops) {
          const prev = beforeById.get(o.id);
          if (!prev) {
            deltaOps.push(o);
          } else {
            for (const [key, value] of Object.entries(o.props)) {
              if (JSON.stringify(prev.props[key]) !== JSON.stringify(value)) {
                deltaOps.push({ op: "set", id: o.id, key, value });
              }
            }
          }
        }
        if (deltaOps.length > 0) {
          opsJson = JSON.stringify({ schema: afterParsed.schema, ops: deltaOps });
        }
        buffer = encodeUtf8Buffer(raw);
        mimeType = "application/json;charset=utf-8";
        break;
      }
      case "solve": {
        buffer = encodeUtf8Buffer(model.solve(req.trade));
        mimeType = "application/json;charset=utf-8";
        break;
      }
      case "validate": {
        buffer = encodeUtf8Buffer(model.validate(req.standard));
        mimeType = "application/json;charset=utf-8";
        break;
      }
      case "spatialQuery": {
        buffer = encodeUtf8Buffer(model.spatialQuery(req.queryJson));
        mimeType = "application/json;charset=utf-8";
        break;
      }
      case "applySketchBatch": {
        const planned = model.planSketch(req.sketchJson);
        if (!req.dryRun) {
          model.apply(planned);
        }
        opsJson = planned;
        const payload = JSON.stringify({
          ops: planned,
          hash: model.hash(),
          generation: model.generation(),
        });
        buffer = encodeUtf8Buffer(payload);
        mimeType = "application/json;charset=utf-8";
        break;
      }
    }

    if (cancelled.delete(id)) {
      post({ type: "error", id, code: "cancelled", message: "request cancelled" });
      return;
    }

    post(
      {
        type: "result",
        id,
        buffer,
        mimeType,
        hash: model.hash(),
        generation: model.generation(),
        opsJson,
      },
      [buffer],
    );
  } catch (err: unknown) {
    cancelled.delete(id);
    const message = err instanceof Error ? err.message : String(err);
    post({ type: "error", id, code: "error", message });
  }
}

self.addEventListener("message", (event: MessageEvent<WorkerRequest>) => {
  void handleRequest(event.data);
});
