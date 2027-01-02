/**
 * Dedicated ES-module stateless compute Web Worker hosting its own `bim-wasm` instance.
 *
 * Requires NO `SharedArrayBuffer` and NO `COOP`/`COEP` headers. Executes heavy operations
 * (`composeSheet`, `exportModel`, `exportView`, `importIfc`, `routeSystem`, `solve`, `validate`,
 * `spatialQuery`, `applySketchBatch`) off the main thread and transfers result `ArrayBuffer`s
 * zero-copy back to the main thread.
 */
export {};
