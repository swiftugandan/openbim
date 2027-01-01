import type { ToolId } from "../state/types";

export interface ToolDef {
  readonly id: ToolId;
  readonly testId: string;
  readonly label: string;
  readonly shortcut: string;
  readonly hint: string;
  readonly toggle?: boolean;
}

export const TOOL_DEFS: readonly ToolDef[] = [
  {
    id: "select",
    testId: "tool-select",
    label: "Select",
    shortcut: "S",
    hint: "Click an element in 3D or 2D to inspect · Drag to orbit 3D / pan 2D",
  },
  {
    id: "wall",
    testId: "tool-wall",
    label: "Wall",
    shortcut: "W",
    hint: "Click start and end points on the plan · Esc to cancel",
  },
  {
    id: "slab",
    testId: "tool-slab",
    label: "Slab",
    shortcut: "",
    hint: "Click 3+ corners on the plan · Double-click or Enter to finish · Esc to cancel",
  },
  {
    id: "door",
    testId: "tool-door",
    label: "Door",
    shortcut: "",
    hint: "Click along a wall on the plan to place a door opening · Esc to cancel",
  },
  {
    id: "furniture",
    testId: "tool-furniture",
    label: "Furniture",
    shortcut: "",
    hint: "Select a furniture product and click on the plan to place it · Esc to cancel",
  },
  {
    id: "section-box",
    testId: "tool-section-box",
    label: "Section Box",
    shortcut: "",
    hint: "Toggle 6-plane capped section box in 3D",
    toggle: true,
  },
];

export function getToolDef(id: ToolId): ToolDef {
  return TOOL_DEFS.find((t) => t.id === id) ?? TOOL_DEFS[0]!;
}
