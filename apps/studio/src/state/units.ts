export type DisplayUnits = "mm" | "m" | "ft-in";

export function isDisplayUnits(v: unknown): v is DisplayUnits {
  return v === "mm" || v === "m" || v === "ft-in";
}

export function formatLength(metres: number, units: DisplayUnits): string {
  if (!Number.isFinite(metres)) return "0";
  if (units === "m") {
    return `${metres.toFixed(2)} m`;
  }
  if (units === "ft-in") {
    const neg = metres < 0;
    const totalIn = Math.round(Math.abs(metres) / 0.0254);
    const ft = Math.floor(totalIn / 12);
    const inch = totalIn % 12;
    return `${neg ? "-" : ""}${ft}'-${inch}"`;
  }
  return `${Math.round(metres * 1000)} mm`;
}

export function formatArea(areaM2: number, units: DisplayUnits): string {
  if (!Number.isFinite(areaM2)) return "0 m²";
  if (units === "ft-in") {
    return `${(areaM2 * 10.763910416709722).toFixed(1)} ft²`;
  }
  return `${areaM2.toFixed(2)} m²`;
}

export function formatElevation(metres: number, units: DisplayUnits): string {
  if (!Number.isFinite(metres)) return "+0.00 m";
  const sign = metres >= -1e-9 ? "+" : "";
  if (units === "ft-in") {
    return `${metres >= -1e-9 ? "+" : ""}${formatLength(metres, "ft-in")}`;
  }
  if (units === "mm") {
    return `${sign}${Math.round(metres * 1000)} mm`;
  }
  return `${sign}${metres.toFixed(2)} m`;
}

export function formatCoords(x: number, y: number, units: DisplayUnits): string {
  return `x ${formatLength(x, units)}  y ${formatLength(y, units)}`;
}
