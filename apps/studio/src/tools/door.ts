import type { StudioStore } from "../state/store";
import type { Point2 } from "../state/types";
import { hitTestWalls } from "./geometry";

export function placeDoorOnPlan(
  store: StudioStore,
  point: Point2,
  extraTolWorld: number,
): boolean {
  const walls = store.getWallsOnLevel(store.getActiveLevelId());
  const hit = hitTestWalls(store.getEntitiesMap(), walls, point, extraTolWorld);
  if (!hit || hit.projection.length < 0.25) {
    return false;
  }
  const created = store.createDoor(hit.wall.id, hit.projection.along, hit.projection.length);
  return created !== null;
}
