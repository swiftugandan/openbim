import type * as ThreeNS from "three";
import type { BimModel } from "../types";
/**
 * Mounts the model into a Three.js Group whose BufferAttributes and index wrap the
 * WebAssembly linear-memory typed-array views directly (zero copy), with PBR materials
 * (`MeshStandardMaterial` / `MeshPhysicalMaterial` for transmissive glass) assigned via
 * `BufferGeometry` groups.
 */
export declare function mountThree(model: BimModel, THREE: typeof ThreeNS): ThreeNS.Group;
