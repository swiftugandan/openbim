// Interactive accessible 3D viewport gizmos:
//  - Orientation view cube (clickable Front/Back/Left/Right/Top/Iso faces)
//  - Draggable 6-face section-box handles (-x/+x/-y/+y/-z/+z)
//  - Live constraint dimension handles showing active bounding spans in metres

import type { CameraState, SceneBounds, SectionBox, Vec3 } from "../types";
import { computeCameraBasis, computeViewProj } from "./math";

export type SectionFaceId = "minX" | "maxX" | "minY" | "maxY" | "minZ" | "maxZ";

export interface GizmoCallbacks {
  getCamera(): CameraState;
  getBounds(): SceneBounds;
  getSectionBox(): SectionBox | null;
  setCamera(eye: Vec3, target: Vec3, fovY: number): void;
  setSectionBox(min: Vec3, max: Vec3 | null): void;
}

export interface ViewportGizmos {
  sync(): void;
  dispose(): void;
}

interface FaceDef {
  id: SectionFaceId;
  label: string;
  axis: 0 | 1 | 2;
  isMax: boolean;
  sign: 1 | -1;
}

const SECTION_FACES: readonly FaceDef[] = [
  { id: "minX", label: "Section -X face handle", axis: 0, isMax: false, sign: -1 },
  { id: "maxX", label: "Section +X face handle", axis: 0, isMax: true, sign: 1 },
  { id: "minY", label: "Section -Y face handle", axis: 1, isMax: false, sign: -1 },
  { id: "maxY", label: "Section +Y face handle", axis: 1, isMax: true, sign: 1 },
  { id: "minZ", label: "Section -Z face handle", axis: 2, isMax: false, sign: -1 },
  { id: "maxZ", label: "Section +Z face handle", axis: 2, isMax: true, sign: 1 },
];

const VIEW_PRESETS: readonly { id: string; label: string; dir: readonly [number, number, number] }[] = [
  { id: "top", label: "Top", dir: [0.001, -0.001, 1] },
  { id: "front", label: "Front", dir: [0, -1, 0.08] },
  { id: "back", label: "Back", dir: [0, 1, 0.08] },
  { id: "left", label: "Left", dir: [-1, 0, 0.08] },
  { id: "right", label: "Right", dir: [1, 0, 0.08] },
  { id: "iso", label: "Iso", dir: [1, -1, 0.8] },
];

function projectWorld(
  vp: Float32Array,
  p: readonly [number, number, number],
  w: number,
  h: number,
): [number, number] | null {
  const x = p[0], y = p[1], z = p[2];
  const cx = vp[0]! * x + vp[4]! * y + vp[8]! * z + vp[12]!;
  const cy = vp[1]! * x + vp[5]! * y + vp[9]! * z + vp[13]!;
  const cw = vp[3]! * x + vp[7]! * y + vp[11]! * z + vp[15]!;
  if (!Number.isFinite(cw) || cw <= 0.05) return null;
  const ndcX = cx / cw;
  const ndcY = cy / cw;
  if (ndcX < -1.2 || ndcX > 1.2 || ndcY < -1.2 || ndcY > 1.2) return null;
  return [(ndcX * 0.5 + 0.5) * w, (0.5 - ndcY * 0.5) * h];
}

export function mountViewportGizmos(
  canvas: HTMLCanvasElement,
  cb: GizmoCallbacks,
): ViewportGizmos {
  if (typeof document === "undefined" || !canvas.parentElement) {
    return { sync() {}, dispose() {} };
  }

  const parent = canvas.parentElement;
  const prevPos = parent.style.position;
  if (getComputedStyle(parent).position === "static") {
    parent.style.position = "relative";
  }

  const overlay = document.createElement("div");
  overlay.dataset.testid = "viewport-gizmos";
  overlay.setAttribute("role", "region");
  overlay.setAttribute("aria-label", "3D viewport gizmos");
  overlay.style.cssText =
    "position:absolute;inset:0;pointer-events:none;overflow:hidden;z-index:10;font-family:ui-sans-serif,system-ui,sans-serif;";

  // --- Orientation View Cube ---
  const cube = document.createElement("div");
  cube.dataset.testid = "view-cube";
  cube.setAttribute("role", "group");
  cube.setAttribute("aria-label", "Orientation view cube");
  cube.style.cssText =
    "position:absolute;top:12px;right:12px;display:grid;grid-template-columns:repeat(3,34px);gap:3px;padding:4px;border-radius:8px;background:rgba(15,23,42,0.72);backdrop-filter:blur(6px);pointer-events:auto;box-shadow:0 2px 10px rgba(0,0,0,0.28);";

  const presetButtons = new Map<string, HTMLButtonElement>();
  const onPresetClick = (dir: readonly [number, number, number]): void => {
    const cam = cb.getCamera();
    const dx = cam.eye[0] - cam.target[0];
    const dy = cam.eye[1] - cam.target[1];
    const dz = cam.eye[2] - cam.target[2];
    const dist = Math.max(2.0, Math.hypot(dx, dy, dz));
    const len = Math.hypot(dir[0], dir[1], dir[2]) || 1;
    cb.setCamera(
      [
        cam.target[0] + (dir[0] / len) * dist,
        cam.target[1] + (dir[1] / len) * dist,
        cam.target[2] + (dir[2] / len) * dist,
      ],
      cam.target,
      cam.fovY,
    );
  };

  for (const preset of VIEW_PRESETS) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.face = preset.id;
    btn.textContent = preset.label.slice(0, 3).toUpperCase();
    btn.setAttribute("aria-label", `Orient camera to ${preset.label} view`);
    btn.style.cssText =
      "height:24px;border:1px solid rgba(255,255,255,0.2);border-radius:4px;background:rgba(30,41,59,0.85);color:#f8fafc;font-size:10px;font-weight:600;cursor:pointer;padding:0;line-height:1;";
    btn.addEventListener("click", () => onPresetClick(preset.dir));
    cube.appendChild(btn);
    presetButtons.set(preset.id, btn);
  }
  overlay.appendChild(cube);

  // --- Draggable 6-Face Section-Box Handles ---
  const handlesRoot = document.createElement("div");
  handlesRoot.dataset.testid = "section-box-gizmo";
  handlesRoot.setAttribute("role", "group");
  handlesRoot.setAttribute("aria-label", "Section box face handles");
  handlesRoot.style.cssText = "position:absolute;inset:0;pointer-events:none;";

  const handleButtons = new Map<SectionFaceId, HTMLButtonElement>();
  let dragging: {
    face: FaceDef;
    startX: number;
    startY: number;
    startBox: SectionBox;
    axisPxPerMetre: [number, number];
  } | null = null;

  const onPointerMove = (ev: PointerEvent): void => {
    if (!dragging) return;
    const dx = ev.clientX - dragging.startX;
    const dy = ev.clientY - dragging.startY;
    const [ax, ay] = dragging.axisPxPerMetre;
    const denom = ax * ax + ay * ay;
    if (denom < 1e-6) return;
    const deltaM = (dx * ax + dy * ay) / denom;
    const min: [number, number, number] = [...dragging.startBox.min];
    const max: [number, number, number] = [...dragging.startBox.max];
    const { axis, isMax } = dragging.face;
    const minGap = 0.25;
    if (isMax) {
      max[axis] = Math.max(min[axis] + minGap, dragging.startBox.max[axis] + deltaM);
    } else {
      min[axis] = Math.min(max[axis] - minGap, dragging.startBox.min[axis] + deltaM);
    }
    cb.setSectionBox(min, max);
  };

  const onPointerUp = (): void => {
    if (!dragging) return;
    dragging = null;
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
  };

  const vpScratch = new Float32Array(16);

  for (const face of SECTION_FACES) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.handle = face.id;
    btn.textContent = `${face.sign > 0 ? "+" : "−"}${"XYZ"[face.axis]}`;
    btn.setAttribute("aria-label", face.label);
    btn.style.cssText =
      "position:absolute;transform:translate(-50%,-50%);min-width:28px;height:20px;padding:0 4px;border-radius:999px;border:1px solid #0f172a;background:#f59e0b;color:#0f172a;font-size:10px;font-weight:700;cursor:grab;pointer-events:auto;box-shadow:0 1px 4px rgba(0,0,0,0.35);display:none;";

    btn.addEventListener("pointerdown", (ev: PointerEvent) => {
      const box = cb.getSectionBox();
      if (!box) return;
      ev.preventDefault();
      ev.stopPropagation();
      const rect = canvas.getBoundingClientRect();
      const w = Math.max(1, rect.width || canvas.width || 1);
      const h = Math.max(1, rect.height || canvas.height || 1);
      computeViewProj(cb.getCamera(), w, h, false, vpScratch);
      const center: [number, number, number] = [
        0.5 * (box.min[0] + box.max[0]),
        0.5 * (box.min[1] + box.max[1]),
        0.5 * (box.min[2] + box.max[2]),
      ];
      center[face.axis] = face.isMax ? box.max[face.axis] : box.min[face.axis];
      const next: [number, number, number] = [...center];
      next[face.axis] += 1.0;
      const p0 = projectWorld(vpScratch, center, w, h);
      const p1 = projectWorld(vpScratch, next, w, h);
      const axisPx: [number, number] =
        p0 && p1 && Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) > 0.5
          ? [p1[0] - p0[0], p1[1] - p0[1]]
          : [face.axis === 0 ? 40 : 0, face.axis === 2 ? -40 : 20];

      dragging = {
        face,
        startX: ev.clientX,
        startY: ev.clientY,
        startBox: { min: [...box.min], max: [...box.max] },
        axisPxPerMetre: axisPx,
      };
      window.addEventListener("pointermove", onPointerMove);
      window.addEventListener("pointerup", onPointerUp);
    });

    btn.addEventListener("keydown", (ev: KeyboardEvent) => {
      const box = cb.getSectionBox();
      if (!box) return;
      const step = ev.shiftKey ? 1.0 : 0.25;
      let delta = 0;
      if (ev.key === "ArrowRight" || ev.key === "ArrowUp") delta = step;
      else if (ev.key === "ArrowLeft" || ev.key === "ArrowDown") delta = -step;
      else return;
      ev.preventDefault();
      const min: [number, number, number] = [...box.min];
      const max: [number, number, number] = [...box.max];
      if (face.isMax) {
        max[face.axis] = Math.max(min[face.axis] + 0.25, max[face.axis] + delta);
      } else {
        min[face.axis] = Math.min(max[face.axis] - 0.25, min[face.axis] + delta);
      }
      cb.setSectionBox(min, max);
    });

    handlesRoot.appendChild(btn);
    handleButtons.set(face.id, btn);
  }
  overlay.appendChild(handlesRoot);

  // --- Live Constraint Dimension Readout & Handles ---
  const dimBar = document.createElement("div");
  dimBar.dataset.testid = "dimension-gizmo";
  dimBar.setAttribute("role", "status");
  dimBar.setAttribute("aria-label", "Live model and section dimensions");
  dimBar.style.cssText =
    "position:absolute;left:12px;bottom:12px;padding:4px 8px;border-radius:6px;background:rgba(15,23,42,0.72);color:#f8fafc;font-size:11px;font-variant-numeric:tabular-nums;pointer-events:auto;backdrop-filter:blur(6px);";
  overlay.appendChild(dimBar);

  parent.appendChild(overlay);

  const sync = (): void => {
    const cam = cb.getCamera();
    const box = cb.getSectionBox();
    const bounds = cb.getBounds();
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(1, rect.width || canvas.width || 1);
    const h = Math.max(1, rect.height || canvas.height || 1);

    // Highlight active view preset button closest to camera direction.
    const basis = computeCameraBasis(cam, w, h);
    let bestId = "";
    let bestDot = -Infinity;
    for (const preset of VIEW_PRESETS) {
      const len = Math.hypot(preset.dir[0], preset.dir[1], preset.dir[2]) || 1;
      const dot =
        -(basis.fwd[0] * preset.dir[0] + basis.fwd[1] * preset.dir[1] + basis.fwd[2] * preset.dir[2]) /
        len;
      if (dot > bestDot) {
        bestDot = dot;
        bestId = preset.id;
      }
    }
    for (const [id, btn] of presetButtons) {
      btn.style.background = id === bestId ? "#2563eb" : "rgba(30,41,59,0.85)";
    }

    // Position 6-face section box handles when section box is active.
    if (box) {
      computeViewProj(cam, w, h, false, vpScratch);
      for (const face of SECTION_FACES) {
        const btn = handleButtons.get(face.id)!;
        const p: [number, number, number] = [
          0.5 * (box.min[0] + box.max[0]),
          0.5 * (box.min[1] + box.max[1]),
          0.5 * (box.min[2] + box.max[2]),
        ];
        p[face.axis] = face.isMax ? box.max[face.axis] : box.min[face.axis];
        const pt = projectWorld(vpScratch, p, w, h);
        if (pt) {
          btn.style.display = "inline-flex";
          btn.style.alignItems = "center";
          btn.style.justifyContent = "center";
          btn.style.left = `${Math.max(18, Math.min(w - 18, pt[0]))}px`;
          btn.style.top = `${Math.max(14, Math.min(h - 14, pt[1]))}px`;
        } else {
          btn.style.display = "none";
        }
      }
      const dx = (box.max[0] - box.min[0]).toFixed(2);
      const dy = (box.max[1] - box.min[1]).toFixed(2);
      const dz = (box.max[2] - box.min[2]).toFixed(2);
      dimBar.textContent = `Section: ${dx} × ${dy} × ${dz} m`;
    } else {
      for (const btn of handleButtons.values()) {
        btn.style.display = "none";
      }
      const dx = (bounds.maxX - bounds.minX).toFixed(2);
      const dy = (bounds.maxY - bounds.minY).toFixed(2);
      const dz = (bounds.maxZ - bounds.minZ).toFixed(2);
      dimBar.textContent = `Bounds: ${dx} × ${dy} × ${dz} m`;
    }
  };

  sync();

  const dispose = (): void => {
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
    overlay.remove();
    parent.style.position = prevPos;
  };

  return { sync, dispose };
}
