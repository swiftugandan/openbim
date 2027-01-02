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
    id: "window",
    testId: "tool-window",
    label: "Window",
    shortcut: "",
    hint: "Click along a wall on the plan to place a window opening · Esc to cancel",
  },
  {
    id: "roof",
    testId: "tool-roof",
    label: "Roof",
    shortcut: "",
    hint: "Click 3+ corners on the plan · Double-click or Enter to create a roof · Esc to cancel",
  },
  {
    id: "stair",
    testId: "tool-stair",
    label: "Stair",
    shortcut: "",
    hint: "Click start and direction on the plan to place a stair · Esc to cancel",
  },
  {
    id: "column",
    testId: "tool-column",
    label: "Column",
    shortcut: "",
    hint: "Click on the plan to place a structural column · Esc to cancel",
  },
  {
    id: "beam",
    testId: "tool-beam",
    label: "Beam",
    shortcut: "",
    hint: "Click start and end points on the plan to place a structural beam · Esc to cancel",
  },
  {
    id: "furniture",
    testId: "tool-furniture",
    label: "Furniture",
    shortcut: "",
    hint: "Select a furniture product and click on the plan to place it · Esc to cancel",
  },
  {
    id: "space",
    testId: "tool-space",
    label: "Space",
    shortcut: "",
    hint: "Click inside a room on the plan to place a Space label · Esc to cancel",
  },
  {
    id: "grid",
    testId: "tool-grid",
    label: "Grid",
    shortcut: "",
    hint: "Click start and end points on the plan to place a structural grid line · Esc to cancel",
  },
  {
    id: "dimension",
    testId: "tool-dimension",
    label: "Dimension",
    shortcut: "",
    hint: "Click two points on the plan to place an associative dimension · Esc to cancel",
  },
  {
    id: "port",
    testId: "tool-port",
    label: "Port",
    shortcut: "",
    hint: "Click on the plan to place an MEP port (first is source, subsequent are sinks) · Esc to cancel",
  },
  {
    id: "segment",
    testId: "tool-segment",
    label: "Segment",
    shortcut: "",
    hint: "Click two MEP ports on the plan to connect them with a segment · Esc to cancel",
  },
  {
    id: "line",
    testId: "tool-line",
    label: "Line",
    shortcut: "L",
    hint: "Click start and end points in 3D, or type a length and press Enter · Esc to cancel",
  },
  {
    id: "rect",
    testId: "tool-rect",
    label: "Rect",
    shortcut: "R",
    hint: "Click opposite corners in 3D, or type width,depth (e.g. 4000,3000) and Enter · Esc to cancel",
  },
  {
    id: "circle",
    testId: "tool-circle",
    label: "Circle",
    shortcut: "C",
    hint: "Click centre then radius point in 3D, or type a radius and Enter · Esc to cancel",
  },
  {
    id: "arc",
    testId: "tool-arc",
    label: "Arc",
    shortcut: "A",
    hint: "Click centre, start, and end angle in 3D, or type degrees and Enter · Esc to cancel",
  },
  {
    id: "pushpull",
    testId: "tool-pushpull",
    label: "Push/Pull",
    shortcut: "P",
    hint: "Click a face and pull or type distance · Ctrl/Cmd new face · Double-click repeats · Esc cancels",
  },
  {
    id: "move",
    testId: "tool-move",
    label: "Move",
    shortcut: "M",
    hint: "Click start and end or type distance · Ctrl/Cmd toggles copy · After copy type x5, 5x or /5",
  },
  {
    id: "rotate",
    testId: "tool-rotate",
    label: "Rotate",
    shortcut: "Q",
    hint: "Click centre, start direction, then end or type degrees about +Z · Ctrl/Cmd toggles copy",
  },
  {
    id: "scale",
    testId: "tool-scale",
    label: "Scale",
    shortcut: "Shift+S",
    hint: "Click origin, then click or type a factor (e.g. 2) or x,y,z factors · Esc cancels",
  },
  {
    id: "offset",
    testId: "tool-offset",
    label: "Offset",
    shortcut: "F",
    hint: "Click a face, move pointer inward/outward and click or type distance · Esc cancels",
  },
  {
    id: "followme",
    testId: "tool-followme",
    label: "Follow Me",
    shortcut: "",
    hint: "Click a profile face, click each path point, then press Enter to sweep · Esc cancels",
  },
  {
    id: "tape",
    testId: "tool-tape",
    label: "Tape",
    shortcut: "T",
    hint: "Click start point or edge, then click or type length to place a Guide · Esc cancels",
  },
  {
    id: "eraser",
    testId: "tool-eraser",
    label: "Eraser",
    shortcut: "E",
    hint: "Click an edge (or guide) to erase it; erasing between coplanar faces merges them",
  },
  {
    id: "paint",
    testId: "tool-paint",
    label: "Paint",
    shortcut: "B",
    hint: "Select a product in Catalogues and click a face to paint it · Esc cancels",
  },
  {
    id: "orbit",
    testId: "tool-orbit",
    label: "Orbit",
    shortcut: "",
    hint: "Drag in 3D (or middle-drag anytime) to orbit camera",
  },
  {
    id: "pan",
    testId: "tool-pan",
    label: "Pan",
    shortcut: "",
    hint: "Drag in 3D (or Shift+middle-drag anytime) to pan camera",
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
