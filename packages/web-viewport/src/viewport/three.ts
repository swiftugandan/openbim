import type * as ThreeNS from "three";
import type { BimModel } from "../types";
import { MATERIAL_STRIDE } from "./math";

/**
 * Mounts the model into a Three.js Group using `THREE.InstancedMesh` over canonical
 * `family*()` / `instances()` / `instanceMesh()` / `materials()` zero-copy views (`spec/web.md`).
 */
export function mountThree(model: BimModel, THREE: typeof ThreeNS): ThreeNS.Group {
  const group = new THREE.Group();
  const famPos = model.familyPositions();
  const famNorm = model.familyNormals();
  const famIdx = model.familyIndices();
  const famTriMat = model.familyTriangleMaterial();
  const famRanges = model.familyRanges();
  const instances = model.instances();
  const instMesh = model.instanceMesh();
  const instEntity = model.instanceEntity();
  const matTable = model.materials();

  const familyCount = Math.floor(famRanges.length / 4);
  const instanceCount = Math.min(
    Math.floor(instances.length / 16),
    instMesh.length,
    instEntity.length,
  );
  if (familyCount === 0 || instanceCount === 0 || famPos.length === 0) {
    return group;
  }

  // Build PBR material palette from the packed 12-float material table.
  const matCount = Math.floor(matTable.length / MATERIAL_STRIDE);
  const materials: ThreeNS.Material[] = [];
  if (matCount > 0) {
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
  } else {
    materials.push(
      new THREE.MeshStandardMaterial({
        color: 0x8c96a6,
        roughness: 0.78,
        metalness: 0.05,
      }),
    );
  }

  // Group visible instance indices by their canonical family mesh index.
  const byFamily: number[][] = Array.from({ length: familyCount }, () => []);
  for (let i = 0; i < instanceCount; i++) {
    const f = instMesh[i]!;
    if (f >= familyCount) continue;
    const off = i * 16;
    const normSum =
      Math.abs(instances[off] ?? 0) +
      Math.abs(instances[off + 1] ?? 0) +
      Math.abs(instances[off + 2] ?? 0) +
      Math.abs(instances[off + 4] ?? 0) +
      Math.abs(instances[off + 5] ?? 0) +
      Math.abs(instances[off + 6] ?? 0) +
      Math.abs(instances[off + 8] ?? 0) +
      Math.abs(instances[off + 9] ?? 0) +
      Math.abs(instances[off + 10] ?? 0);
    if (normSum < 1e-9) continue;
    byFamily[f]!.push(i);
  }

  const tmpMat = new THREE.Matrix4();
  for (let f = 0; f < familyCount; f++) {
    const list = byFamily[f]!;
    if (list.length === 0) continue;

    const rBase = f * 4;
    const vOff = famRanges[rBase]!;
    const vCnt = famRanges[rBase + 1]!;
    const iOff = famRanges[rBase + 2]!;
    const iCnt = famRanges[rBase + 3]!;
    if (vCnt === 0 || iCnt === 0) continue;

    const posSlice = famPos.subarray(vOff * 3, (vOff + vCnt) * 3);
    const normSlice = famNorm.subarray(vOff * 3, (vOff + vCnt) * 3);
    const idxSlice = famIdx.subarray(iOff, iOff + iCnt);

    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(posSlice, 3));
    geometry.setAttribute("normal", new THREE.BufferAttribute(normSlice, 3));
    geometry.setIndex(new THREE.BufferAttribute(idxSlice, 1));

    // Group contiguous triangle material runs matching familyTriangleMaterial().
    const tOff = Math.floor(iOff / 3);
    const tCnt = Math.floor(iCnt / 3);
    if (tCnt > 0 && materials.length > 1) {
      let runStart = 0;
      let curMat = Math.min(famTriMat[tOff] ?? 0, materials.length - 1);
      for (let t = 1; t < tCnt; t++) {
        const m = Math.min(famTriMat[tOff + t] ?? 0, materials.length - 1);
        if (m !== curMat) {
          geometry.addGroup(runStart * 3, (t - runStart) * 3, curMat);
          runStart = t;
          curMat = m;
        }
      }
      geometry.addGroup(runStart * 3, (tCnt - runStart) * 3, curMat);
    }

    const matArg = materials.length === 1 ? materials[0]! : materials;
    const instanced = new THREE.InstancedMesh(geometry, matArg, list.length);
    instanced.name = `openbim-family-${f}`;
    instanced.frustumCulled = false;

    const entityIndices: number[] = new Array(list.length);
    for (let k = 0; k < list.length; k++) {
      const idx = list[k]!;
      const off = idx * 16;
      tmpMat.fromArray(instances, off);
      instanced.setMatrixAt(k, tmpMat);
      entityIndices[k] = instEntity[idx]!;
    }
    instanced.instanceMatrix.needsUpdate = true;
    instanced.userData.familyId = f;
    instanced.userData.entityIndices = entityIndices;
    group.add(instanced);
  }

  return group;
}
