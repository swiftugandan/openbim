// Physical solar azimuth/elevation calculation (NOAA / Meeus simplified SPA, <0.1° accuracy).
// Matches `crates/bim-render/src/solar.rs` for zero drift when a model omits `solarPosition()`.

export interface SolarAngles {
  readonly azimuthTrueDeg: number;
  readonly azimuthModelDeg: number;
  readonly elevationDeg: number;
  readonly apparentElevationDeg: number;
  readonly declinationDeg: number;
  readonly equationOfTimeMin: number;
}

function isLeapYear(year: number): boolean {
  return (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
}

function daysInMonth(year: number, month: number): number {
  switch (month) {
    case 1:
    case 3:
    case 5:
    case 7:
    case 8:
    case 10:
    case 12:
      return 31;
    case 4:
    case 6:
    case 9:
    case 11:
      return 30;
    case 2:
      return isLeapYear(year) ? 29 : 28;
    default:
      return 0;
  }
}

function daysFromCivil(y: number, m: number, d: number): number {
  const yy = y - (m <= 2 ? 1 : 0);
  const era = Math.floor((yy >= 0 ? yy : yy - 399) / 400);
  const yoe = yy - era * 400;
  const doy = Math.floor((153 * (m + (m > 2 ? -3 : 9)) + 2) / 5) + d - 1;
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  return era * 146097 + doe - 719468;
}

function modPos(x: number, m: number): number {
  return ((x % m) + m) % m;
}

function deg2rad(deg: number): number {
  return (deg * Math.PI) / 180;
}

function rad2deg(rad: number): number {
  return (rad * 180) / Math.PI;
}

export function parseIso8601UnixSecs(input: string): number {
  const s = input.trim();
  const match =
    /^(\d{4})-(\d{2})-(\d{2})[Tt ](\d{2}):(\d{2})(?::(\d{2}(?:\.\d+)?))?([Zz]|[+-]\d{2}(?::?\d{2})?)$/.exec(
      s,
    );
  if (!match) {
    throw new Error(`invalid ISO-8601 timestamp "${input}" (must include Z or ±HH:MM offset)`);
  }
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const hour = Number(match[4]);
  const minute = Number(match[5]);
  const second = match[6] ? Number(match[6]) : 0;
  const tz = match[7]!;

  if (year < 1900 || year > 2200) {
    throw new Error(`year ${year} out of supported range 1900..=2200`);
  }
  const dim = daysInMonth(year, month);
  if (dim === 0 || day < 1 || day > dim || hour > 23 || minute > 59 || second >= 60) {
    throw new Error(`invalid calendar date/time in "${input}"`);
  }

  let offsetSecs = 0;
  if (tz !== "Z" && tz !== "z") {
    const sign = tz[0] === "+" ? 1 : -1;
    const tail = tz.slice(1).replace(":", "");
    const oh = Number(tail.slice(0, 2));
    const om = tail.length === 4 ? Number(tail.slice(2, 4)) : 0;
    if (oh > 14 || om > 59 || (oh === 14 && om > 0)) {
      throw new Error(`timezone offset out of range in "${input}"`);
    }
    offsetSecs = sign * (oh * 3600 + om * 60);
  }

  const localSecs = daysFromCivil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second;
  return localSecs - offsetSecs;
}

function atmosphericRefractionDeg(elevDeg: number): number {
  if (elevDeg > 85) return 0;
  if (elevDeg > 5) {
    const te = Math.tan(deg2rad(elevDeg));
    return (58.1 / te - 0.07 / te ** 3 + 0.000086 / te ** 5) / 3600;
  }
  if (elevDeg > -0.575) {
    return (
      (1735 + elevDeg * (-518.2 + elevDeg * (103.4 + elevDeg * (-12.79 + elevDeg * 0.711)))) /
      3600
    );
  }
  return (-20.772 / Math.tan(deg2rad(elevDeg))) / 3600;
}

export function solarPositionIso(
  iso: string,
  latitudeDeg = 0,
  longitudeDeg = 0,
  trueNorthAngleRad = 0,
): SolarAngles {
  const unixSecs = parseIso8601UnixSecs(iso);
  const jd = 2440587.5 + unixSecs / 86400;
  const t = (jd - 2451545) / 36525;

  const l0Deg = modPos(280.46646 + t * (36000.76983 + t * 0.0003032), 360);
  const mDeg = 357.52911 + t * (35999.05029 - 0.0001537 * t);
  const mRad = deg2rad(mDeg);
  const e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);

  const cDeg =
    Math.sin(mRad) * (1.914602 - t * (0.004817 + 0.000014 * t)) +
    Math.sin(2 * mRad) * (0.019993 - 0.000101 * t) +
    Math.sin(3 * mRad) * 0.000289;
  const trueLonDeg = l0Deg + cDeg;
  const omegaRad = deg2rad(125.04 - 1934.136 * t);
  const lambdaRad = deg2rad(trueLonDeg - 0.00569 - 0.00478 * Math.sin(omegaRad));

  const eps0Deg = 23 + (26 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60) / 60;
  const epsRad = deg2rad(eps0Deg + 0.00256 * Math.cos(omegaRad));

  const decRad = Math.asin(Math.max(-1, Math.min(1, Math.sin(epsRad) * Math.sin(lambdaRad))));

  const l0Rad = deg2rad(l0Deg);
  const y = Math.tan(epsRad * 0.5) ** 2;
  const eotMin =
    4 *
    rad2deg(
      y * Math.sin(2 * l0Rad) -
        2 * e * Math.sin(mRad) +
        4 * e * y * Math.sin(mRad) * Math.cos(2 * l0Rad) -
        0.5 * y * y * Math.sin(4 * l0Rad) -
        1.25 * e * e * Math.sin(2 * mRad),
    );

  const utcMinutes = modPos(unixSecs, 86400) / 60;
  const tstMin = modPos(utcMinutes + eotMin + 4 * longitudeDeg, 1440);
  const haDeg = tstMin * 0.25 < 0 ? tstMin * 0.25 + 180 : tstMin * 0.25 - 180;
  const haRad = deg2rad(haDeg);
  const latRad = deg2rad(Math.max(-90, Math.min(90, latitudeDeg)));

  const east = -Math.cos(decRad) * Math.sin(haRad);
  const north =
    Math.sin(decRad) * Math.cos(latRad) - Math.cos(decRad) * Math.sin(latRad) * Math.cos(haRad);
  const up = Math.max(
    -1,
    Math.min(
      1,
      Math.sin(decRad) * Math.sin(latRad) + Math.cos(decRad) * Math.cos(latRad) * Math.cos(haRad),
    ),
  );

  const elevationDeg = rad2deg(Math.asin(up));
  const apparentElevationDeg = elevationDeg + atmosphericRefractionDeg(elevationDeg);
  const azimuthTrueDeg = modPos(rad2deg(Math.atan2(east, north)), 360);
  const azimuthModelDeg = modPos(azimuthTrueDeg - rad2deg(trueNorthAngleRad), 360);

  return {
    azimuthTrueDeg,
    azimuthModelDeg,
    elevationDeg,
    apparentElevationDeg,
    declinationDeg: rad2deg(decRad),
    equationOfTimeMin: eotMin,
  };
}
