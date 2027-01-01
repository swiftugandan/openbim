import type { StudioStore } from "../state/store";
import { asNum, asNumList, asText } from "../state/types";

export interface SavedCamera {
  readonly eye: [number, number, number];
  readonly target: [number, number, number];
  readonly fov: number;
}

export class ScenesPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly listEl: HTMLUListElement;
  private readonly onSaveScene: () => void;
  private readonly onRestoreScene: (cam: SavedCamera) => void;
  private lastSig = "";

  constructor(
    store: StudioStore,
    callbacks: {
      onSaveScene: () => void;
      onRestoreScene: (cam: SavedCamera) => void;
    },
  ) {
    this.store = store;
    this.onSaveScene = callbacks.onSaveScene;
    this.onRestoreScene = callbacks.onRestoreScene;

    const section = document.createElement("section");
    section.className = "inspector-section scenes-section";
    section.dataset.testid = "scenes";
    section.setAttribute("aria-labelledby", "scenes-heading");

    const heading = document.createElement("h2");
    heading.id = "scenes-heading";
    heading.className = "panel-heading";
    heading.textContent = "Scenes";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "scenes-controls";

    const saveBtn = document.createElement("button");
    saveBtn.type = "button";
    saveBtn.className = "pane-btn validate-btn scenes-save-btn";
    saveBtn.dataset.testid = "scene-save";
    saveBtn.textContent = "Save Scene";
    saveBtn.addEventListener("click", () => {
      this.onSaveScene();
    });
    controls.appendChild(saveBtn);
    section.appendChild(controls);

    const body = document.createElement("div");
    body.className = "panel-body scenes-body";
    this.listEl = document.createElement("ul");
    this.listEl.className = "scene-list";
    body.appendChild(this.listEl);
    section.appendChild(body);

    this.element = section;
  }

  sync(): void {
    const scenes = this.store.getScenes();
    const sig = scenes
      .map((s) => `${s.id}:${asText(s.props.name, s.id)}`)
      .join("|");
    if (sig === this.lastSig) return;
    this.lastSig = sig;
    this.listEl.innerHTML = "";

    if (scenes.length === 0) {
      const li = document.createElement("li");
      li.className = "empty-hint";
      li.textContent = "Save the current camera view to jump back to it later.";
      this.listEl.appendChild(li);
      return;
    }

    for (const scene of scenes) {
      const name = asText(scene.props.name, scene.id);
      const li = document.createElement("li");
      li.className = "scene-item";

      const restoreBtn = document.createElement("button");
      restoreBtn.type = "button";
      restoreBtn.className = "scene-btn";
      restoreBtn.dataset.testid = `scene-${scene.id}`;
      restoreBtn.textContent = name;
      restoreBtn.addEventListener("click", () => {
        const live = this.store.getEntity(scene.id);
        if (!live || live.kind !== "Scene") return;
        const eye = asNumList(live.props.eye);
        const target = asNumList(live.props.target);
        const fov = asNum(live.props.fov, 0.8);
        if (eye.length === 3 && target.length === 3 && fov > 0 && fov < Math.PI) {
          this.onRestoreScene({
            eye: [eye[0]!, eye[1]!, eye[2]!],
            target: [target[0]!, target[1]!, target[2]!],
            fov,
          });
        }
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "scene-del-btn";
      delBtn.setAttribute("aria-label", `Delete scene ${name}`);
      delBtn.title = `Delete ${name}`;
      delBtn.textContent = "×";
      delBtn.addEventListener("click", () => {
        this.store.deleteEntity(scene.id);
      });

      li.append(restoreBtn, delBtn);
      this.listEl.appendChild(li);
    }
  }
}
