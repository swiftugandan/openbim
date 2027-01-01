import type { StudioStore } from "../state/store";

const AVATAR_COLORS = [
  "#1d4ed8", // blue (contrast > 6.6:1 with #fff)
  "#047857", // emerald (contrast > 5.4:1 with #fff)
  "#b45309", // amber (contrast > 5.0:1 with #fff)
  "#6d28d9", // violet (contrast > 7.4:1 with #fff)
  "#be123c", // rose (contrast > 6.2:1 with #fff)
  "#0f766e", // teal (contrast > 5.4:1 with #fff)
];

export class PresencePanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private lastSig = "";

  constructor(store: StudioStore) {
    this.store = store;
    const wrap = document.createElement("div");
    wrap.className = "presence-list";
    wrap.dataset.testid = "presence";
    wrap.setAttribute("role", "list");
    wrap.setAttribute("aria-label", "Active collaborators");
    this.element = wrap;
  }

  sync(): void {
    const peers = this.store.getPresence();
    const status = this.store.getSyncStatus();
    const sig = `${status}|${peers.map((p) => `${p.peer}:${p.colorIndex}:${p.label}`).join(",")}`;
    if (sig === this.lastSig) return;
    this.lastSig = sig;

    this.element.innerHTML = "";
    if (peers.length === 0) {
      const local = document.createElement("span");
      local.className = "presence-avatar presence-local";
      local.setAttribute("role", "listitem");
      local.setAttribute("aria-label", "Local session (offline)");
      local.title = "Local session";
      local.textContent = "LO";
      this.element.appendChild(local);
      return;
    }

    for (const p of peers) {
      const avatar = document.createElement("span");
      avatar.className = "presence-avatar";
      avatar.setAttribute("role", "listitem");
      avatar.style.backgroundColor = AVATAR_COLORS[Math.abs(p.colorIndex) % AVATAR_COLORS.length]!;
      avatar.setAttribute("aria-label", `Peer ${p.label}`);
      avatar.title = `Peer ${p.label}`;
      avatar.textContent = p.label;
      this.element.appendChild(avatar);
    }
  }
}
