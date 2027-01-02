import type * as ThreeNS from "three";
import type { BimModel } from "../types";
/**
 * Mounts the model into a Three.js Group using `THREE.InstancedMesh` over canonical
 * `family*()` / `instances()` / `instanceMesh()` / `materials()` zero-copy views (`spec/web.md`).
 */
export declare function mountThree(model: BimModel, THREE: typeof ThreeNS): ThreeNS.Group;
