import type { CameraState, SceneBounds, SectionBox, Vec3 } from "../types";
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
export declare function mountViewportGizmos(canvas: HTMLCanvasElement, cb: GizmoCallbacks): ViewportGizmos;
