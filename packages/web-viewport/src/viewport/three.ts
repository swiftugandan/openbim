import type * as ThreeNS from "three";
import type { BimModel } from "../types";
import { MATERIAL_STRIDE } from "./math";

/**
 * Mounts the model into a Three.js Group whose BufferAttributes and index wrap the
 * WebAssembly linear-memory typed-array views directly (zero copy), with PBR materials
 * (`MeshStandardMaterial` / `MeshPhysicalMaterial` for transmissive glass) assigned via
 * `BufferGeometry` groups.
 */
export function mountThree(model: BimModel, THREE: typeof ThreeNS): ThreeNS.Group {
  const group = new THREE.Group();
  const positions = model.positions();
  const normals = model.normals();
  const indices = model.indices();

  if (positions.length === 0 || indices.length === 0) {
    return group;
  }

  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
  geometry.setAttribute("normal", new THREE.BufferAttribute(normals, 3));
  geometry.setIndex(new THREE.BufferAttribute(indices, 1));

  const matTable = model.materials?.();
  const triMat = model.triangleMaterial?.();
  const matCount = matTable ? Math.floor(matTable.length / MATERIAL_STRIDE) : 0;

  if (matCount > 0 && matTable && triMat && triMat.length > 0) {
    const materials: ThreeNS.Material[] = [];
    for (let m = 0; m < matCount; m++) {
      const base = m * MATERIAL_STRIDE;
      const r = matTable[base] ?? 0.65;
      const g = matTable[base + 1] ?? 0.68;
      const b = matTable[base + 2] ?? 0.72;
      const a = matTable[base + 3] ?? 1.0;
      const roughness = matTable[base + 4] ?? 0.78;
      const metalness = matTable[base + 5] ?? 0.05;
      const transmission = matTable[base + 6] ?? 0.0;
      const color = new THREE.Color(r, g, b);

      if (transmission > 0.05 || a < 0.98) {
        materials.push(
          new THREE.MeshPhysicalMaterial({
            color,
            roughness,
            metalness,
            transmission,
            transparent: true,
            opacity: Math.max(0.15, Math.min(a, 1.0 - transmission * 0.75)),
            side: THREE.DoubleSide,
            depthWrite: false,
          }),
        );
      } else {
        materials.push(
          new THREE.MeshStandardMaterial({
            color,
            roughness,
            metalness,
          }),
        );
      }
    }

    const triCount = Math.min(triMat.length, Math.floor(indices.length / 3));
    if (triCount > 0) {
      let runStart = 0;
      let curMat = Math.min(triMat[0] ?? 0, matCount - 1);
      for (let t = 1; t < triCount; t++) {
        const m = Math.min(triMat[t] ?? 0, matCount - 1);
        if (m !== curMat) {
          geometry.addGroup(runStart * 3, (t - runStart) * 3, curMat);
          runStart = t;
          curMat = m;
        }
      }
      geometry.addGroup(runStart * 3, (triCount - runStart) * 3, curMat);
    }

    const mesh = new THREE.Mesh(geometry, materials.length === 1 ? materials[0]! : materials);
    mesh.name = "openbim-model";
    mesh.frustumCulled = false;
    group.add(mesh);
  } else {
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
