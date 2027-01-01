import type * as ThreeNS from "three";
import type { BimModel } from "../types";

/**
 * Mounts the model into a Three.js Group whose BufferAttributes and index wrap the
 * WebAssembly linear-memory typed-array views directly (zero copy).
 */
export function mountThree(model: BimModel, THREE: typeof ThreeNS): ThreeNS.Group {
  const group = new THREE.Group();
  const positions = model.positions();
  const normals = model.normals();
  const indices = model.indices();

  if (positions.length > 0 && indices.length > 0) {
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
    geometry.setAttribute("normal", new THREE.BufferAttribute(normals, 3));
    geometry.setIndex(new THREE.BufferAttribute(indices, 1));
    const material = new THREE.MeshStandardMaterial({
      color: 0x8c96a6,
      roughness: 0.78,
      metalness: 0.05,
    });
    const mesh = new THREE.Mesh(geometry, material);
    mesh.name = "openbim-model";
    mesh.frustumCulled = false;
    group.add(mesh);
  }

  return group;
}
